// discipline-allow: test-bloat-ratio covers src/main/java/si/goat/mobile/features/{threads,usage}/ capability projection and sanitizer (separate tree from src/test/)
package si.goat.mobile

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
import si.goat.mobile.features.threads.approvalDetails
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.declineApprovalWithDraft
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog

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

    @Test
    fun catalogProjectsNormalizedCapabilitySummaryAndExactEfforts() {
        val rich = """{
            "slug":"model-rich","name":"Model Rich",
            "capabilities":{
                "contextWindowTokens":1048576,"maxOutputTokens":65536,
                "inputModalities":{"image":true,"pdf":true},
                "videoInput":{"maxBytes":1024},"audioInput":{"maxBytes":1024},
                "supportsWebSearch":true,"supportsMultiAgent":true,
                "retirementAt":"2027-06-01T00:00:00Z","upgradeTargetSlug":"model-v2",
                "optionDescriptors":[
                    {"id":"reasoningEffort","label":"Reasoning","type":"select","role":"reasoning",
                     "options":[{"id":"low","label":"Low"},{"id":"medium","label":"Medium","isDefault":true},
                                {"id":"ultrathink","label":"Ultrathink"},{"id":"persistent","label":"Persistent"}],
                     "promptInjectedValues":["ultrathink"]},
                    {"id":"fastMode","label":"Fast Mode","type":"boolean","currentValue":false}
                ]
            }
        }"""
        val option = models(provider("codex", rich)).single()
        val caps = option.capabilities
        assertEquals("1M", caps.contextLabel)
        assertEquals("64K", caps.maxOutputLabel)
        assertEquals(listOf("image", "video", "audio", "pdf"), caps.modalities)
        assertTrue(caps.hasReasoning)
        assertTrue(caps.hasFast)
        assertTrue(caps.hasWebSearch)
        assertTrue(caps.hasMultiAgent)
        assertTrue(caps.isRetiring)
        assertEquals("model-v2", caps.upgradeTargetSlug)
        assertEquals(listOf("low", "medium"), caps.effortOptions.map { it.id })
        assertEquals("medium", caps.defaultEffortId)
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
}
