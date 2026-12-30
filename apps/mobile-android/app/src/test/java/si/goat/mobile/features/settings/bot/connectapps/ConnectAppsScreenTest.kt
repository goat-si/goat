package si.goat.mobile.features.settings.bot.connectapps

import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.transport.fleetMachines
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.bot.ConnectorOAuthReturns

/** The Connect apps screen against the phone's real client and a fake computer. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w412dp-h892dp-xhdpi")
class ConnectAppsScreenTest {
    private var screen: TestScreen? = null
    private val language = Locale.getDefault()
    private val opened = mutableListOf<SettingsRoute>()
    private lateinit var controller: ConnectAppsController

    @Before
    fun setUp() {
        Locale.setDefault(Locale.ENGLISH)
        ConnectorOAuthReturns.resetForTests()
    }

    @After
    fun tearDown() {
        screen?.close()
        Locale.setDefault(language)
        RuntimeEnvironment.setFontScale(1f)
    }

    private fun korean() {
        Locale.setDefault(Locale.KOREAN)
        RuntimeEnvironment.setQualifiers("+ko")
    }

    private val two = listOf("env-1" to "Mac Studio", "env-2" to "준의 아주 긴 이름을 가진 MacBook Pro 16")

    private fun TestScope.show(computer: LiveComputer, dark: Boolean = false, sheet: Boolean = false): TestScreen {
        computer.attach(this)
        controller = ConnectAppsController(LiveConnectAppsSource.of(computer.client), CoroutineScope(backgroundScope.coroutineContext + UnconfinedTestDispatcher(testScheduler)))
        controller.machinesChanged(computer.client.workspace.value.fleetMachines(), "env-1")
        screen?.close()
        return TestScreen(dark) {
            if (sheet) ConnectAppsSheet(controller, onClose = { opened += SettingsRoute.LEGAL }, onOpenSettings = { opened += it })
            else ConnectAppsScreen(controller, onClose = {}, onOpenSettings = { opened += it })
        }.also { screen = it }
    }

    private fun computer(vararg connectors: JSONObject, change: JSONObject.() -> Unit = {}) = LiveComputer(two).also {
        it.snapshot = Wire.snapshot(*connectors) {
            googleOpen()
            change()
        }
    }

    /** The bot moves to another AI, and the computer sends its ruling on that one. */
    private fun LiveComputer.answerWith(driver: String, policy: String = "personal_plan_confirm", source: String = "subscription_oauth", plan: String? = null, reason: String? = null) {
        useAi(driver, source = source, plan = plan)
        snapshot.put("googleAiTransfer", Wire.ruling(policy, "$driver-$source-$plan", driver) { put("reason", reason) })
        controller.refresh()
    }

    @Test
    fun googleAsksWithAnEmptyBoxAndADeadButton() = runTest {
        val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth")) { googleHasOneTap() }
        val ui = show(live)
        ui.await("the apps") { ui.has("Google Calendar") }
        ui.click("Google Calendar, Sign in")
        assertTrue("${ui.texts()}", ui.has(ASKED))
        assertFalse("The button waits for the box", ui.canClick("Agree and connect"))
        assertEquals("The box starts empty", false, ui.isChecked(AGREE))
        ui.capture("consent-en")
        ui.click("Cancel")
        assertFalse(ui.has(ASKED))
        assertTrue("Cancel sent nothing", live.requests.none { it.first == "POST" })
        ui.click("Google Calendar, Sign in")
        ui.click(AGREE)
        assertEquals(true, ui.isChecked(AGREE))
        ui.click(AGREE)
        assertFalse("Taking the tick away takes the button away", ui.canClick("Agree and connect"))
        ui.click(AGREE)
        ui.click("Agree and connect")
        ui.await("the sign-in") { live.posts("/api/connectors/oauth/login").isNotEmpty() }
        assertEquals("google-calendar", live.posts("/api/connectors/oauth/login").single().getString("server"))
        assertTrue("${ui.texts()}", ui.has("Connecting…"))
    }

    @Test
    fun theQuestionNamesTheAiAndSaysExactlyWhatWasAgreedOn() = runTest {
        korean()
        val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth"))
        var ui = show(live)
        live.answerWith("codex", plan = "plus")
        ui.await("the apps") { ui.has("Google Calendar") }
        ui.click("Google Calendar, 설정하기")
        listOf(
            "Google 데이터를 ChatGPT에 보낼까요?",
            "요청과 설정한 루틴(예약 작업)을 처리하는 데 필요한 일정 내용이 OpenAI로 전송됩니다. 계정 설정에 따라 AI 학습에 쓰일 수 있으니 먼저 학습 설정을 꺼 주세요. GOAT는 이 설정이 꺼졌는지 직접 확인할 수 없습니다.",
            AGREE_KO, "설정 방법", "취소", "동의하고 연결", "개인정보처리방침(Limited Use)",
        ).forEach { assertTrue("$it is missing in ${ui.texts()}", ui.has(it)) }
        assertFalse(ui.canClick("동의하고 연결"))
        ui.click("설정 방법")
        assertEquals("https://help.openai.com/en/articles/7730893-data-controls-in-chatgpt", ui.openedPage())
        ui.click("개인정보처리방침(Limited Use)")
        assertEquals("https://trygoat.ai/privacy-policy", ui.openedPage())
        assertFalse("Reading is no consent", ui.canClick("동의하고 연결"))
        ui.capture("consent-personal-ko")
        ui.click("취소")
        live.answerWith("claudeAgent", plan = "max")
        ui.click("Google Calendar, 설정하기")
        assertTrue("A personal Claude plan has the empty box and the dead button", ui.isChecked(AGREE_KO) == false && !ui.canClick("동의하고 연결"))
        ui.capture("consent-personal-claude-ko")
        assertTrue("Korean ends the name right: ${ui.texts()}", ui.has("일정 내용이 Anthropic으로 전송됩니다."))
        ui.click("취소")
        live.answerWith("codex", "commercial_or_api_confirm", source = "byok_api_key")
        ui.click("Google Calendar, 설정하기")
        assertTrue("${ui.texts()}", ui.has("요청과 설정한 루틴(예약 작업)을 처리하는 데 필요한 일정 내용이 OpenAI로 전송됩니다.") && !ui.has("학습"))
        assertTrue("An API key needs a yes but no box", ui.canClick("동의하고 연결") && ui.isChecked(AGREE_KO) == null)
        ui.capture("consent-api-ko")
        assertTrue(live.requests.none { it.first == "POST" })
    }

    @Test
    fun freeGeminiIsRefusedWithAWayOut() = runTest {
        korean()
        val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth")) { googleHasOneTap() }
        val ui = show(live)
        live.answerWith("antigravity", "free_gemini_blocked", source = "byok_api_key", reason = "gemini_api_key_unverified_billing")
        ui.await("the apps") { ui.has("Google Calendar") }
        ui.click("Google Calendar, 로그인")
        assertTrue("${ui.texts()}", ui.has("무료 Gemini API는 입력 내용을 제품 개선에 사용할 수 있어 Google 데이터를 보내지 않습니다. 다른 AI를 선택해 주세요."))
        assertFalse("Nothing to agree to", ui.has("동의하고 연결") || ui.has(AGREE_KO))
        ui.capture("consent-free-gemini-ko")
        ui.click("AI 변경")
        assertEquals(listOf(SettingsRoute.GOAT_BOT), opened)
        assertTrue(live.requests.none { it.first == "POST" })
    }

    @Test
    fun everyBlockedReasonHasItsOwnWords() = runTest {
        korean()
        val words = mapOf(
            "gemini_api_key_unverified_billing" to "무료 Gemini API는 입력 내용을",
            "antigravity_personal_telemetry_unverified" to "Antigravity 개인 계정이",
            "unverified_provider_training_policy" to "Grok에서 AI 학습을 끌 수 있는지",
            "gemini_key_not_ruled_out" to "무료 Gemini API 키를 쓰고 있을 가능성",
            "unknown_provider_or_plan" to "사용 중인 AI나 요금제를",
            "a_reason_from_the_future" to "사용 중인 AI나 요금제를",
        )
        for ((reason, sentence) in words) {
            val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth")) {
                googleHasOneTap()
                put("googleAiTransfer", JSONObject().put("policy", "free_gemini_blocked").put("reason", reason).put("providerId", "grok").put("fingerprint", "f").put("canAttestPaidGeminiKey", true))
            }
            val ui = show(live)
            ui.await("the apps") { ui.has("Google Calendar") }
            ui.click("Google Calendar, 로그인")
            assertTrue("$reason: ${ui.texts()}", ui.has(sentence) && ui.canClick("AI 변경") && ui.canClick("닫기"))
            assertEquals("Only a Gemini key can be vouched for ($reason)", reason == "gemini_api_key_unverified_billing", ui.has("결제를 연결한 유료 키예요."))
            assertFalse(ui.has("동의하고 연결"))
            ui.capture("blocked-$reason")
            assertTrue(live.requests.none { it.first == "POST" })
        }
    }

    @Test
    fun theComputersNoAtTheLastMomentOpensNothing() = runTest {
        val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth")) {
            googleHasOneTap()
            put("googleAiTransfer", JSONObject().put("policy", "commercial_or_api_confirm").put("providerId", "codex").put("planTier", "team").put("fingerprint", "f"))
        }
        live.answers["/api/connectors/google-ai-transfer/consent"] = { 403 to """{"code":"google_ai_transfer_blocked","reason":"unverified_provider_training_policy"}""" }
        val ui = show(live)
        ui.await("the apps") { ui.has("Google Calendar") }
        ui.click("Google Calendar, Sign in")
        ui.click("Agree and connect")
        ui.await("the reason") { ui.has("Google data can't be sent to this AI") }
        assertTrue("The reason came through the tunnel: ${ui.texts()}", ui.has("whether training can be turned off"))
        assertTrue(live.posts("/api/connectors/oauth/login").isEmpty())
        ui.click("Close")
        live.answers["/api/connectors/google-ai-transfer/consent"] = {
            live.snapshot.getJSONObject("googleAiTransfer").put("fingerprint", "g").put("policy", "personal_plan_confirm")
            409 to """{"code":"google_ai_transfer_fingerprint_stale"}"""
        }
        ui.click("Google Calendar, Sign in")
        ui.click("Agree and connect")
        ui.await("the new question") { ui.has(AGREE) }
        assertFalse(ui.canClick("Agree and connect"))
        assertTrue(live.posts("/api/connectors/oauth/login").isEmpty())
    }

    @Test
    fun aPaidGeminiKeyShowsBothFactsAndAnEmptyBox() = runTest {
        korean()
        fun ruling(policy: String, attested: Boolean) = JSONObject().put("policy", policy).put("providerId", "antigravity").put("planTier", "api_key").put("accountId", "acct-digest").put("fingerprint", "key-1")
            .put("reason", "gemini_api_key_unverified_billing").put("canAttestPaidGeminiKey", true).put("paidGeminiKeyAttested", attested)
        val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth")) {
            googleHasOneTap()
            put("googleAiTransfer", ruling("free_gemini_blocked", false))
        }
        live.answers["/api/connectors/google-ai-transfer/paid-gemini-key"] = {
            live.snapshot.put("googleAiTransfer", ruling("commercial_or_api_confirm", true))
            200 to "{}"
        }
        val ui = show(live)
        live.useAi("antigravity", source = "byok_api_key")
        ui.await("the apps") { ui.has("Google Calendar") }
        ui.click("Google Calendar, 로그인")
        val box = "결제를 연결한 유료 키예요."
        for (fact in listOf("GOAT가 유료 결제 여부를 직접 확인할 수 없습니다.", "무료 키의 입력 내용은 Google 제품 개선에 사용되고 사람이 검토할 수 있습니다.", box)) assertTrue("$fact is missing in ${ui.texts()}", ui.has(fact))
        assertEquals(false, ui.isChecked(box))
        assertFalse(ui.canClick("확인하고 계속"))
        assertFalse("The digest stays off the screen", ui.has("acct-digest"))
        ui.capture("consent-paid-gemini-ko")
        ui.click(box)
        ui.click("확인하고 계속")
        ui.await("the question itself") { ui.has("Google 데이터를 Gemini에 보낼까요?") }
        val told = live.posts("/api/connectors/google-ai-transfer/paid-gemini-key").single()
        assertEquals(listOf("antigravity", "key-1", "true"), listOf("providerInstanceId", "fingerprint", "attested").map { told.get(it).toString() })
        assertTrue("Nothing was agreed to yet", live.posts("/api/connectors/oauth/login").isEmpty())
        ui.click("동의하고 연결")
        ui.await("the sign-in") { live.posts("/api/connectors/oauth/login").isNotEmpty() }
        val yes = live.posts("/api/connectors/google-ai-transfer/consent").single()
        assertEquals(listOf("google-calendar", "key-1", "true"), listOf("connectorId", "fingerprint", "consented").map { yes.get(it).toString() })
    }

    @Test
    fun aYesTheComputerCannotKeepOpensNothing() = runTest {
        for (status in listOf(404, 405, 501, 500)) {
            val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth")) {
                googleHasOneTap()
                put("googleAiTransfer", JSONObject().put("policy", "commercial_or_api_confirm").put("providerId", "codex").put("planTier", "team").put("fingerprint", "f"))
            }
            live.answers["/api/connectors/google-ai-transfer/consent"] = { status to "{}" }
            val ui = show(live)
            ui.await("the apps") { ui.has("Google Calendar") }
            ui.click("Google Calendar, Sign in")
            ui.click("Agree and connect")
            ui.await("the answer") { live.posts("/api/connectors/google-ai-transfer/consent").isNotEmpty() }
            ui.settle()
            assertTrue("HTTP $status", live.posts("/api/connectors/oauth/login").isEmpty())
        }
    }

    @Test
    fun backAndATapOutsideAreNoConsent() = runTest {
        val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth")) { googleHasOneTap() }
        val ui = show(live)
        ui.await("the apps") { ui.has("Google Calendar") }
        for (leave in listOf<(TestScreen) -> Unit>({ it.pressBack() }, { it.tapOutside() })) {
            ui.click("Google Calendar, Sign in")
            ui.click(AGREE)
            leave(ui)
            assertFalse("${ui.texts()}", ui.has(ASKED))
            assertTrue("Leaving sent nothing", live.requests.none { it.first == "POST" })
        }
        ui.click("Google Calendar, Sign in")
        assertEquals("The tick of the last time is gone", false, ui.isChecked(AGREE))
    }

    @Test
    fun aConnectorNamedLikeAChannelIsARowOfItsOwn() = runTest {
        val live = computer(Wire.connector("github", "pending_approval") { put("displayName", "GitHub server").put("catalogPresetId", JSONObject.NULL) }) {
            put("channels", JSONArray(listOf(Wire.channel("github", true))))
            put("pendingApprovals", JSONArray().put(JSONObject().put("kind", "install_preview").put("approvalId", "a1").put("approvalHash", "h1").put("connectorId", "github")))
        }
        val ui = show(live)
        ui.await("the apps") { ui.has("GitHub server") }
        ui.click("GitHub server, Review")
        assertTrue("Its own page opens", ui.has("A bot asked to add this app."))
        ui.click("Back")
        ui.type("Search apps", "github")
        assertTrue(ui.has("GitHub server") && ui.has("Works with your code and reviews."))
        ui.type("Search apps", "")
        assertFalse("The GitHub sign-in is not counted", ui.has("1 connected"))
    }

    @Test
    fun aGuidedGoogleAppExplainsTheClientAndCatchesAWrongOne() = runTest {
        korean()
        val live = computer(Wire.connector("gmail", "needs_auth", "needs_auth"))
        val ui = show(live)
        ui.await("the apps") { ui.has("Gmail") }
        ui.click("Gmail, 설정하기")
        ui.click(AGREE_KO)
        ui.click("동의하고 연결")
        assertTrue("${ui.texts()}", ui.has("Google 클라이언트 설정이 필요합니다") && ui.has("Google Cloud 열기"))
        ui.capture("google-setup-ko")
        ui.type("클라이언트 ID", "my-project-123")
        assertTrue(ui.has("Google 클라이언트 ID는 .apps.googleusercontent.com으로 끝나요"))
        assertFalse(ui.canClick("저장하고 로그인"))
        ui.type("클라이언트 ID", "123-abc.apps.googleusercontent.com")
        ui.click("저장하고 로그인")
        ui.await("the sign-in") { live.posts("/api/connectors/oauth/login").isNotEmpty() }
        val saved = live.posts("/api/connectors/vault-secret").single()
        assertEquals("oauth_client_id" to "123-abc.apps.googleusercontent.com", saved.getString("slotName") to saved.getString("value"))
    }

    @Test
    fun aSavedGoogleClientThatIsWrongCanBeReplaced() = runTest {
        val live = computer(Wire.connector("gmail", "needs_auth", "needs_auth")) { put("ownClientIds", JSONArray().put("gmail")) }
        val ui = show(live)
        ui.await("the apps") { ui.canClick("Gmail, Sign in") }
        controller.open("gmail")
        ui.settle()
        ui.click("Change Google client")
        ui.type("Client ID", "new-1.apps.googleusercontent.com")
        ui.click("Save and sign in")
        ui.await("the question") { ui.has(ASKED) }
        assertTrue("Saved, but nothing opens before the yes", live.posts("/api/connectors/oauth/login").isEmpty())
        assertEquals(
            "The old secret goes with the old ID",
            listOf("oauth_client_secret" to " ", "oauth_client_id" to "new-1.apps.googleusercontent.com"),
            live.posts("/api/connectors/vault-secret").map { it.getString("slotName") to it.getString("value") },
        )
        ui.click(AGREE)
        ui.click("Agree and connect")
        ui.await("the sign-in") { live.posts("/api/connectors/oauth/login").isNotEmpty() }
    }

    private fun JSONObject.googleHasOneTap() {
        val catalog = getJSONArray("catalog")
        (0 until catalog.length()).map(catalog::getJSONObject).filter { it.getString("category") == "google_workspace" }.forEach { it.put("managedOauthClient", true) }
    }

    private companion object {
        const val AGREE = "I turned off the training setting and agree to the transfer."
        const val AGREE_KO = "학습 설정을 껐으며, 전송에 동의합니다."
        const val ASKED = "Send Google data to"
    }
}
