package si.goat.mobile

import android.view.View
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.security.MessageDigest
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.LiveRequestWire
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ChatApprovalBinding
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.approvalDetails
import si.goat.mobile.features.threads.detail.ComposerModelPickerSheet
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadMessageActionTarget
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.declineApprovalWithDraft
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Android Beta .24 lane A5: the model picker, approvals and thread actions. Everything here only uses what already existed
 * before the lane, so the same file runs, and fails, on its base commit.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta24modelapprovals"])
class Beta24ModelApprovalsTest : Beta23BranchingHarness() {
    private val catalog = LiveGoatCoreClientUsageAndCatalog(clockMs = { 1_000L })
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)

    @After
    fun endScope() {
        scope.cancel()
        catalog.clearEnvironment(env)
    }

    private fun models(vararg providers: String): List<ComposerModelOption> {
        catalog.handleProvidersFrame(env, JSONObject("""{"type":"providers","providers":[${providers.joinToString(",")}]}"""))
        return catalog.availableModels(env)
    }

    private fun provider(id: String, models: String, probe: String = """"installed":true,"auth":{"status":"authenticated"}""", extra: String = "") =
        """{"instanceId":"$id","driver":"$id","displayName":"${id.replaceFirstChar(Char::uppercase)}","enabled":true$extra,"probe":{$probe,"models":[$models]}}"""

    private val claude = provider(
        "claude",
        """{"slug":"opus","name":"Opus","isDefault":true,"capabilities":{"optionDescriptors":[
            {"id":"effort","label":"Reasoning","type":"select","options":[{"id":"low","label":"Low"},{"id":"xhigh","label":"Extra High","isDefault":true}]},
            {"id":"ultracode","label":"Ultracode","type":"boolean"},
            {"id":"contextWindow","label":"Context Window","type":"select","options":[{"id":"200k","label":"200k","isDefault":true},{"id":"1m","label":"1M"}]}]}},
           {"slug":"haiku","name":"Haiku","capabilities":{"optionDescriptors":[{"id":"thinking","label":"Thinking","type":"boolean","currentValue":true}]}},
           {"slug":"opus-3","name":"Opus 3","isLegacy":true,"capabilities":null}""",
    )
    private val openCode = provider(
        "opencode",
        """{"slug":"a/gpt","name":"GPT","subProvider":"OpenRouter","capabilities":{"optionDescriptors":[
            {"id":"variant","label":"Reasoning","type":"select","currentValue":"goat:default","options":[{"id":"goat:default","label":"Default"},{"id":"high","label":"High"}]}]}},
           {"slug":"b/gpt","name":"GPT","subProvider":"Azure","capabilities":null}""",
    )
    private val codex = provider(
        "codex",
        """{"slug":"gpt-5.4","name":"GPT-5.4","capabilities":{"optionDescriptors":[{"id":"fastMode","label":"Fast","type":"boolean"}]}}""",
    )

    private fun change(model: ComposerModelOption, effort: String = "", mode: String = "", options: Map<String, ComposerOptionValue> = emptyMap()): JSONObject {
        val current = ComposerSelection(model.id, model.label, providerInstanceId = model.providerInstanceId, mode = "Code")
        return requireNotNull(catalog.buildChangeThreadParams(env, rawThread, current.copy(effort = effort, mode = mode, optionSelections = options), current))
    }

    private fun JSONObject.option(id: String): Any? {
        val options = getJSONObject("modelSelection").optJSONArray("options") ?: JSONArray()
        return (0 until options.length()).map(options::getJSONObject).firstOrNull { it.getString("id") == id }?.get("value")
    }

    // ---- FR-10: Plan ----

    @Test
    fun fr10_thePickerNeverOffersPlan() {
        for (model in models(claude, openCode, codex)) {
            assertFalse("${model.label} options", ModelPickerState.optionEntries(model).any { it.label == "Plan" || it.label == "Code" })
            assertFalse("${model.label} speeds", ModelPickerState.speedModes(model).any { it == "Plan" || it == "Code" })
        }
        assertEquals(listOf("Standard", "Fast"), ModelPickerState.speedModes(catalog.availableModels(env).first { it.id == "gpt-5.4" }))
    }

    @Test
    fun fr10_aChangeInAPlanThreadStillGoesThrough() {
        val params = change(models(claude).first(), effort = "Low", mode = "Plan")
        assertFalse("The computer refuses the whole change over this: $params", params.has("interactionMode"))
        assertEquals("low", params.option("effort"))
    }

    // ---- FR-11: Thinking, Ultracode and OpenCode reasoning ----

    @Test
    fun fr11_openCodeReasoningHasItsSteps() {
        val model = models(openCode).first()
        assertEquals(listOf("Default", "High"), ModelPickerState.effortSteps(model))
        assertEquals("high", change(model, effort = "High").option("variant"))
    }

    @Test
    fun fr11_switchesReachTheComputer() {
        val (opus, haiku) = models(claude)
        assertEquals(false, change(haiku, options = mapOf("thinking" to ComposerOptionValue.Flag(false))).option("thinking"))
        val ultracode = change(opus, effort = "Low", options = mapOf("ultracode" to ComposerOptionValue.Flag(true)))
        assertEquals(true, ultracode.option("ultracode"))
        assertEquals("low", ultracode.option("effort"))
    }

    @Test
    fun fr11_thePickerShowsAndSendsThem() {
        val all = models(claude)
        val sent = mutableListOf<ComposerSelection>()
        fun picker(model: ComposerModelOption, verify: Ui.() -> Unit) = shown({
            ComposerModelPickerSheet(
                models = all, selection = ComposerSelection(model.id, model.label, "Low", "Code", model.providerInstanceId),
                onSelect = { sent += it }, onDismiss = {}, initialFavoriteModelIds = emptySet(), initialHiddenModelIds = emptySet(),
            )
        }, verify)
        picker(all[0]) {
            assertTrue("${texts()}", has("Ultracode") && has("Context Window"))
            press("Ultracode")
            press("Context Window")
            Popups.press("1M")
            assertTrue("${texts()}", has("1M"))
            press("Change model, current Opus")
            press("Close")
            assertEquals(
                mapOf("ultracode" to ComposerOptionValue.Flag(true), "contextWindow" to ComposerOptionValue.Text("1m")),
                sent.single().optionSelections,
            )
        }
        picker(all[1]) { assertTrue("${texts()}", has("Thinking")) }
    }

    // ---- FR-12: legacy, default and sub-provider ----

    @Test
    fun fr12_theCatalogKeepsWhatTheComputerSaysAboutAModel() {
        val all = models(claude, openCode)
        assertEquals(listOf("opus"), all.filter { it.isDefault }.map { it.id })
        assertEquals(listOf("opus-3"), all.filter { it.isLegacy }.map { it.id })
        assertEquals(listOf("OpenRouter", "Azure"), all.filter { it.label == "GPT" }.map { it.subtitle })
        val state = ModelPickerState.open(ComposerSelection("opus", "Opus", providerInstanceId = "claude")).openModelList()
        assertTrue(state.hasLegacyModels(all))
        assertEquals(listOf("opus", "haiku"), state.visibleModels(all).map { it.id })
        assertEquals(listOf("opus", "haiku", "opus-3"), state.toggleShowLegacy().visibleModels(all).map { it.id })
    }

    // ---- FR-13: providers that cannot run ----

    @Test
    fun fr13_modelsOfASignedOutOrMissingProviderAreUnavailable() {
        val one = """{"slug":"m","name":"M","capabilities":null}"""
        fun unavailable(probe: String) = models(provider("codex", one, probe)).single().isUnavailable
        assertTrue(unavailable(""""installed":true,"auth":{"status":"unauthenticated"}"""))
        assertTrue(unavailable(""""installed":false,"auth":{"status":"unknown"}"""))
        assertFalse(unavailable(""""installed":true,"auth":{"status":"authenticated"}"""))
        assertFalse("Not known is not signed out", unavailable(""""installed":true,"auth":{"status":"unknown"}"""))
    }

    // ---- GP-11 and GP-12: approval choices ----

    private val computerUse = """{"type":"request.opened","requestId":"cua_1","kind":"approval","summary":"Allow computer use for Safari: read",
        "context":"Accessibility is on.\nApprove: this run only. Always allow this session: this conversation from now on.","computerUseApp":{"app":"Safari"}}"""

    private fun approval(json: String) = JSONObject(json).let { it.approvalDetails(it.optString("requestId"), it.optString("context")) }

    @Test
    fun gp11_aComputerUseAppCanBeAllowedForTheSession() {
        val card = resolveApprovalPresentation(approval(computerUse))
        assertEquals("Safari", card.title)
        assertEquals(
            listOf(ProviderApprovalDecision.ACCEPT, ProviderApprovalDecision.ACCEPT_FOR_SESSION, ProviderApprovalDecision.DECLINE),
            card.options.map { it.decision },
        )
        assertEquals("Always allow this session", card.options[1].label)
    }

    @Test
    fun gp11_oneCallOfAScriptIsNeverAllowedForTheSession() {
        val card = resolveApprovalPresentation(approval(computerUse.dropLast(1) + ""","codeCellApproval":{"cellId":"c1"}}"""))
        assertEquals("Safari", card.title)
        assertEquals(listOf(ProviderApprovalDecision.ACCEPT, ProviderApprovalDecision.DECLINE), card.options.map { it.decision })
    }

    @Test
    fun gp12_theProvidersAlwaysAllowIsShownAndSent() {
        val request = approval(
            """{"requestId":"r1","requestKind":"mcp-elicitation","appName":"Safari","options":[{"decision":"cancel","label":"Cancel"},
               {"decision":"decline","label":"Decline"},{"decision":"acceptAlways","label":"Always allow"},{"decision":"accept","label":"Allow"}]}""",
        )
        val always = resolveApprovalPresentation(request).options.firstOrNull { it.label == "Always allow" }
        assertNotNull("The card dropped it", always)
        assertEquals("acceptAlways", LiveRequestWire.approval(rawThread, "r1", always!!.decision).getString("outcome"))
        mounted(HostClient(thread = snapshot(approvals = listOf(request)))) { assertNotNull(shown().toString(), find("Always allow")) }
    }

    // ---- NQ-06: a typed answer ----

    private inner class ApprovalHost(
        private val card: PendingApproval, private val log: String, relayed: Boolean = false, private val host: BranchClient = BranchClient(snapshot(approvals = listOf(card)), relayed),
    ) : GoatCoreClient by host, LiveViewHostRpc by host, ThreadExtendedActionsClient by host {
        val answers = mutableListOf<Pair<String, ChatApprovalBinding>>()
        var result: CoreActionResult = CoreActionResult.Accepted
        fun outcomes() = host.params("resolve_request").map { it.getString("outcome") }
        fun declines() = host.params("resolve_request").map { it.getString("outcome") to it.getString("text") }
        override suspend fun sendChatApproval(threadId: String, text: String, binding: ChatApprovalBinding): CoreActionResult {
            answers += text to binding
            return result
        }
        init {
            host.answer = { method, _ ->
                when (method) {
                    "read_page" -> CoreValueResult.Success("""{"threadId":"$rawThread","hasMore":false,"lines":[$log]}""")
                    "resolve_request" -> CoreValueResult.Success("{}")
                    else -> CoreValueResult.Failure("Not scripted")
                }
            }
        }
    }

    private val openedLine = """{"seq":9,"at":"2026-12-22T10:00:00Z","type":"request.opened","requestId":"req-1","kind":"approval","summary":"Run a command","context":"rm -rf build"}"""
    private val card = PendingApproval("req-1", ProviderRequestKind.COMMAND, detail = "rm -rf build")

    /** Types [text] over the open approval and presses Send. */
    private fun type(text: String, host: ApprovalHost, quote: QuotedMessage? = null, verify: (ThreadViewModel) -> Unit) {
        val app = RuntimeEnvironment.getApplication()
        val viewModel = ThreadViewModel(key, host, scope, resolveComposerText = { (it as si.goat.mobile.features.threads.attach.ComposerAttachText.Res).let { r -> app.getString(r.id, *r.args.toTypedArray()) } })
        val controller = ThreadFeedController(key, host, scope)
        settle()
        assertEquals("req-1", controller.uiState.value.approval?.requestId)
        viewModel.updateDraftText(text)
        viewModel.setQuote(quote)
        settle()
        assertTrue("The text went on as a message", declineApprovalWithDraft(viewModel, controller, "no files"))
        settle()
        verify(viewModel)
    }

    @Test
    fun aQuotedYesNeitherApprovesNorDeclines() {
        val quote = QuotedMessage("Shall I also fix the tests?", "m-1")
        val host = ApprovalHost(card, openedLine)
        type("yes", host, quote) { viewModel ->
            assertEquals(emptyList<String>(), host.outcomes())
            assertTrue("It answered the card", host.answers.isEmpty())
            assertEquals("yes" to quote, viewModel.uiState.value.let { it.draftText to it.quote })
            assertEquals("Tap the card to answer it.", viewModel.uiState.value.feedbackMessage)
        }
    }

    /** Nobody can approve what is not on screen, and a "yes" is no reason to decline. */
    @Test
    fun aYesForACutTextSendsNothingAndStays() {
        val cut = card.copy(isTextCut = true)
        for (relayed in listOf(false, true)) for (quote in listOf(null, QuotedMessage("Shall I?", "m-1"))) for (word in listOf("yes", "Yes.", "승인")) {
            val host = ApprovalHost(cut, openedLine, relayed)
            type(word, host, quote) { viewModel ->
                assertEquals(emptyList<String>(), host.outcomes())
                assertTrue(host.answers.isEmpty())
                assertEquals(word to quote, viewModel.uiState.value.let { it.draftText to it.quote })
                assertEquals("This text may be incomplete. You can approve it once the whole request is shown.", viewModel.uiState.value.feedbackMessage)
            }
        }
        val declined = ApprovalHost(cut, openedLine, relayed = true)
        type("no", declined) { assertEquals(listOf("decline"), declined.outcomes()) }
    }

    @Test
    fun declineFeedbackCarriesItsQuoteAndTakesItOutOfTheDraft() {
        QuotedReplies.testCore = QuotedReplyCoreStandIn()
        try {
            for (text in listOf("Do it this way instead", "no")) {
                val host = ApprovalHost(card, openedLine)
                type(text, host, QuotedMessage("Use Gradle.", "m-1")) { viewModel ->
                    assertTrue(host.answers.isEmpty())
                    assertEquals(listOf("decline" to "> Use Gradle.\n\n" + text), host.declines())
                    assertEquals("" to null, viewModel.uiState.value.let { it.draftText to it.quote })
                }
            }
        } finally {
            QuotedReplies.testCore = null
        }
    }

    @Test
    fun nq06_typingYesApprovesTheCard() {
        for (word in listOf("yes", "Yes.", " approve!", "승인", "ㅇㅇ")) {
            val host = ApprovalHost(card, openedLine)
            type(word, host) { viewModel ->
                assertEquals("'$word' declined the approval", emptyList<String>(), host.outcomes())
                val (text, binding) = host.answers.single()
                assertEquals(word.trim(), text.trim())
                assertEquals("req-1", binding.requestId)
                val hash = MessageDigest.getInstance("SHA-256").digest("""["req-1","approval","Run a command","rm -rf build","",""]""".toByteArray())
                assertEquals("sha256:" + hash.joinToString("") { "%02x".format(it) }, binding.approvalContentHash)
                assertEquals("The answer was sent", "", viewModel.uiState.value.draftText)
            }
        }
    }

    @Test
    fun nq06_otherWordsStayAReason() {
        for (text in listOf("yes but keep the cache", "yes?", "use gradle clean")) {
            val host = ApprovalHost(card, openedLine)
            type(text, host) {
                assertEquals(listOf("decline"), host.outcomes())
                assertTrue(host.answers.isEmpty())
            }
        }
    }

    @Test
    fun nq06_typingNoDeclinesOnce() {
        val plain = ApprovalHost(card, openedLine)
        type("no", plain) { assertEquals("no", plain.answers.single().first); assertEquals(emptyList<String>(), plain.outcomes()) }
        val relayed = ApprovalHost(card, openedLine, relayed = true)
        type("거절", relayed) { viewModel ->
            assertEquals("Chat cannot reach it, so it is declined as before", listOf("decline"), relayed.outcomes())
            assertTrue(relayed.answers.isEmpty())
            assertEquals("", viewModel.uiState.value.draftText)
        }
    }

    @Test
    fun nq06_yesNeverDeclinesACardThatNeedsATap() {
        val second = openedLine.replace("req-1", "req-2").replace("\"seq\":9", "\"seq\":10")
        val hosts = mapOf(
            "two open requests" to ApprovalHost(card, "$openedLine,$second"),
            "another computer" to ApprovalHost(card, openedLine, relayed = true),
            "a card that changed" to ApprovalHost(card.copy(detail = "rm -rf /"), openedLine),
            "a computer use request" to ApprovalHost(card, openedLine.dropLast(1) + ",\"computerUseApp\":{\"app\":\"Safari\"}}"),
            "a refusal" to ApprovalHost(card, openedLine).apply { result = CoreActionResult.Rejected("Approval card changed; tap the card to review.") },
        )
        for ((case, host) in hosts) type("yes", host) { viewModel ->
            assertEquals(case, emptyList<String>(), host.outcomes())
            assertEquals("$case: the draft stays", "yes", viewModel.uiState.value.draftText)
            assertNotNull("$case: says why", viewModel.uiState.value.feedbackMessage)
        }
    }

    // ---- TD-03 and TD-04: thread actions ----

    @Test
    fun td03_aResponseCanBeReadAloud() {
        val item = ThreadFeedItem("a1", ThreadMessageKind.ASSISTANT, "", "The build is green.", "now", runId = "r1")
        val noActions = ThreadFeedActions(
            onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
            onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null,
        )
        fun menu(target: ThreadFeedItem, verify: Ui.() -> Unit) = shown({
            MessageMenuOf(ThreadMessageActionTarget(target.id, target, isUser = false, target.body, target.runId), noActions, { _, _ -> })
        }, verify)
        menu(item) { assertTrue("${texts()}", has("Read aloud")) }
        menu(item.copy(isStreaming = true)) { assertFalse("It is still being written", has("Read aloud")) }
    }

    @Test
    fun td04_aChildThreadLinksToItsParent() {
        val client = HostClient(thread = snapshot())
        val threads = client.workspace.value.threads
        val own = threads.first { it.id.endsWith(rawThread) }
        client.know(listOf(own.copy(id = key, environmentId = env, parentThreadId = "parent-1"), own.copy(id = "$env::parent-1", environmentId = env, title = "Plan the release")))
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { register(GoatRouteName.Thread) {} })
        fun screen(verify: Ui.() -> Unit) = shown({
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                ThreadDetailScreen(threadId = rawThread, coreClient = client, onNavigateBack = null, threadRef = GoatThreadRef(env, rawThread), draftStore = drafts)
            }
        }, verify)
        screen {
            press("Thread actions")
            assertTrue("${Popups.texts()}", "Open parent thread" in Popups.texts())
            assertTrue("It names the parent: ${Popups.texts()}", "Plan the release" in Popups.texts())
            Popups.press("Open parent thread")
            assertEquals(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(env, "parent-1"))), navigator.stack.last().route)
        }
        client.know(listOf(own.copy(id = key, environmentId = env, parentThreadId = null)))
        screen {
            press("Thread actions")
            assertTrue("The menu is open", "Copy thread" in Popups.texts())
            assertFalse("Open parent thread" in Popups.texts())
        }
    }

    /** Dropdown menus are windows of their own, which neither harness looks into. */
    private object Popups {
        private fun nodes(): List<SemanticsNode> {
            val owners = mutableListOf<RootForTest>()
            fun walk(view: View) {
                if (view is RootForTest) owners += view
                if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
            WindowInspector.getGlobalWindowViews().forEach(::walk)
            fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
            return owners.flatMap { all(it.semanticsOwner.rootSemanticsNode) }
        }

        private fun textsOf(node: SemanticsNode) = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        fun texts() = nodes().flatMap(::textsOf)
        fun press(text: String) {
            var node: SemanticsNode? = nodes().last { text in textsOf(it) }
            while (node != null && node.config.getOrNull(SemanticsActions.OnClick) == null) node = node.parent
            requireNotNull(node) { "'$text' cannot be pressed" }.config[SemanticsActions.OnClick].action?.invoke()
        }
    }
}
