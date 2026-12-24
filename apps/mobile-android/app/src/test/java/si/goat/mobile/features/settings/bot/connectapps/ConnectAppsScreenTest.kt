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
    fun theFirstScreenIsPlainKoreanAndPromisesOnlyWhatItCanDo() = runTest {
        korean()
        val live = computer(Wire.connector("notion", "needs_auth", "needs_auth"), Wire.connector("google-drive", "needs_auth", "needs_auth"))
        val ui = show(live)
        ui.await("the apps") { ui.has("Gmail") }
        assertTrue("What a Google app needs is said before it is pressed", ui.has("Google 클라이언트 설정 필요"))
        listOf("앱 연결", "0개 연결됨", "전체", "생산성", "커뮤니케이션", "추천", "메일을 읽고 답장 초안을 써요.").forEach { assertTrue("$it is missing in ${ui.texts()}", ui.has(it)) }
        assertTrue(ui.canClick("Notion, 로그인"))
        assertFalse("Gmail is added on the computer", ui.canClick("Gmail, 컴퓨터에서 추가") || ui.canClick("Gmail, 연결"))
        val seen = mutableListOf<String>()
        repeat(8) { step ->
            seen += ui.texts()
            ui.scrollToIndex(step * 4)
        }
        listOf("MCP", "OAuth", "http", "stdio", "official").forEach { word -> assertFalse("$word in ${seen.filter { it.contains(word) }}", seen.any { it.contains(word, ignoreCase = true) }) }
        assertTrue(live.requests.none { it.first == "POST" })
        assertFalse("No password manager is offered", seen.any { it.contains("1Password") || it.contains("비밀번호") })
        ui.capture("connect-apps-ko-light")
    }

    @Test
    fun anAppFromTheComputerOnlyExplainsItself() = runTest {
        val live = computer()
        val ui = show(live)
        ui.await("the apps") { ui.has("Gmail") }
        controller.open("gmail")
        ui.settle()
        assertTrue("${ui.texts()}", ui.has("Add it on your computer") && ui.has("Open GOAT on Mac Studio.") && ui.has("Go to Settings, then Connectors, and add Gmail."))
        live.snapshot = Wire.snapshot(Wire.connector("gmail", "needs_auth", "needs_auth")) { googleOpen() }
        ui.click("Check again")
        ui.await("the way on") { ui.canClick("Set up") }
        assertTrue(live.requests.none { it.first == "POST" })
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
    fun aPersonalClaudePlanInTheDark() = runTest {
        korean()
        val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth"))
        val ui = show(live, dark = true)
        live.answerWith("claudeAgent", plan = "max")
        ui.await("the apps") { ui.has("Google Calendar") }
        ui.click("Google Calendar, 설정하기")
        assertTrue("The question names Claude", ui.has("Google 데이터를 Claude에 보낼까요?") && ui.isChecked(AGREE_KO) == false && !ui.canClick("동의하고 연결"))
        ui.capture("consent-personal-claude-ko-dark")
    }

    @Test
    fun anAppThatIsOffOffersNoClient() = runTest {
        val live = computer(Wire.connector("notion", "needs_auth") { put("enabled", false) })
        val ui = show(live)
        ui.await("the apps") { ui.has("Notion") }
        controller.open("notion")
        ui.settle()
        assertTrue(ui.canClick("Connect") && !ui.canClick("Use my own sign-in client"))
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
            "unverified_provider_training_policy" to "Cursor에서 AI 학습을 끌 수 있는지",
            "gemini_key_not_ruled_out" to "무료 Gemini API 키를 쓰고 있을 가능성",
            "unknown_provider_or_plan" to "사용 중인 AI나 요금제를",
            "a_reason_from_the_future" to "사용 중인 AI나 요금제를",
        )
        for ((reason, sentence) in words) {
            val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth")) {
                googleHasOneTap()
                put("googleAiTransfer", JSONObject().put("policy", "free_gemini_blocked").put("reason", reason).put("providerId", "cursor").put("fingerprint", "f").put("canAttestPaidGeminiKey", true))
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

    @Test
    fun theReturnFromTheBrowserIsSaidInTheScreen() = runTest {
        for ((result, words) in listOf("cancelled" to "Sign-in canceled", "error" to "Sign-in didn't finish. Try again.", "ok" to "Sign-in finished.")) {
            ConnectorOAuthReturns.resetForTests()
            val live = computer(Wire.connector("notion", "needs_auth", "needs_auth"))
            val ui = show(live)
            ui.await("the apps") { ui.has("Notion") }
            ui.click("Notion, Sign in")
            ui.await("the browser") { live.posts("/api/connectors/oauth/login").isNotEmpty() }
            if (result == "ok") live.snapshot = Wire.snapshot(Wire.connector("notion", "connected"))
            assertTrue(ConnectorOAuthReturns.offer("goat2://oauth/connector-callback?state=st-1&result=$result"))
            ui.await("the notice for $result") { ui.has(words) }
            if (result == "ok") ui.await("the count") { ui.has("1 connected") } else ui.await("another try") { ui.canClick("Notion, Retry") }
        }
    }

    @Test
    fun aConnectedAppShowsItsAccountAndCanBeLeft() = runTest {
        val email = "a.very.long.address.for.a.very.long.company@subdomain.example-company.co.kr"
        val live = computer(Wire.connector("notion", "connected") { put("accounts", JSONArray().put(Wire.account("default", "default", email = email))) })
        val ui = show(live)
        ui.await("the count") { ui.has("1 connected") }
        ui.click("1 connected")
        assertTrue("${ui.texts()}", ui.has("Connected apps") && !ui.has("Gmail"))
        controller.open("notion")
        ui.settle()
        assertTrue("The whole address is there: ${ui.texts()}", ui.has(email))
        assertFalse("It is not cut", ui.isCut(email))
        ui.capture("app-page-long-email")
        ui.click("Disconnect")
        ui.await("both calls") { live.posts("/api/connectors/update").isNotEmpty() }
        assertEquals("notion", live.posts("/api/connectors/oauth/revoke").single().getString("server"))
        assertFalse(live.posts("/api/connectors/update").single().getBoolean("enabled"))
    }

    @Test
    fun anotherComputerIsPickedHere() = runTest {
        val live = computer(Wire.connector("notion", "connected"))
        val ui = show(live)
        ui.await("the count") { ui.has("1 connected") }
        ui.click("Computer: Mac Studio. Change")
        ui.await("the computers") { ui.has(two[1].second) }
        ui.clickContaining(two[1].second)
        ui.await("the other computer") { ui.has("${two[1].second} is offline") }
        assertTrue("There is a way on: ${ui.texts()}", ui.canClick("Retry") && ui.has("Open GOAT on that computer, then try again."))
        assertFalse("Nothing of the first computer is left", ui.has("1 connected") || ui.has("Notion"))
        ui.capture("offline")
    }

    @Test
    fun aFailedAnswerAndAnEmptyOneSayWhatToDo() = runTest {
        val broken = computer().also {
            it.snapshotStatus = 500
        }
        var ui = show(broken)
        ui.await("the error") { ui.has("Couldn't load apps") }
        broken.snapshotStatus = 200
        ui.click("Retry")
        ui.await("the apps") { ui.has("Gmail") }
        val empty = LiveComputer(two).also { it.snapshot = JSONObject().put("connectors", JSONArray()) }
        ui = show(empty)
        ui.await("the empty screen") { ui.has("No apps here yet") }
        assertTrue(ui.has("Update GOAT on Mac Studio to see the apps you can connect."))
    }

    @Test
    fun searchNarrowsInKoreanAndCanBeCleared() = runTest {
        korean()
        val ui = show(computer())
        ui.await("the apps") { ui.has("Gmail") }
        ui.type("앱 검색", "노ㅅ")
        assertTrue("${ui.texts()}", ui.has("Notion") && !ui.has("Gmail"))
        assertEquals("What was typed stays as it is", "노ㅅ", ui.fieldText("앱 검색"))
        ui.type("앱 검색", "없는앱")
        assertTrue(ui.has("찾는 앱이 없어요"))
        ui.click("검색어 지우기")
        assertTrue(ui.has("Gmail"))
    }

    @Test
    fun anAppThatCannotBeConnectedYetOffersNothing() = runTest {
        korean()
        val live = computer(Wire.connector("figma", "needs_auth", "needs_auth")) { put("phoneCanInstallCatalog", true) }
        val ui = show(live)
        ui.await("the apps") { ui.has("Gmail") }
        ui.type("앱 검색", "피그마")
        assertTrue("${ui.texts()}", ui.has("Figma") && ui.has("아직 지원하지 않음"))
        listOf("연결", "로그인", "설정하기", "컴퓨터에서 추가", "재시도").forEach { assertFalse("Figma offers $it", ui.canClick("Figma, $it") || ui.has("컴퓨터에서 추가")) }
        ui.capture("unavailable-ko")
        controller.open("figma")
        ui.settle()
        listOf("로그인", "연결", "내 로그인 클라이언트 사용", "다시 로그인").forEach { assertFalse("Its page offers $it", ui.canClick(it)) }
        controller.connect(checkNotNull(controller.state.value.view.app("figma")))
        ui.settle()
        assertTrue(live.requests.none { it.first == "POST" })
    }

    @Test
    fun aChipShowsItsTopicOnly() = runTest {
        val ui = show(computer())
        ui.await("the apps") { ui.has("Gmail") }
        val chip = ui.bounds("Communication")
        assertTrue("The touch box is 48dp: $chip", chip.height >= 48f)
        ui.click("Communication")
        assertTrue("${ui.texts()}", ui.isSelected("Communication") && ui.has("Slack") && !ui.has("Notion"))
        ui.click("All")
        assertTrue(ui.has("Gmail"))
    }

    @Test
    fun theLastRowClearsTheSearchFieldWithAndWithoutTheKeyboard() = runTest {
        val ui = show(computer())
        ui.await("the apps") { ui.has("Gmail") }
        for (keyboard in listOf(0, 320)) {
            ui.keyboard(keyboard)
            ui.scrollToEnd()
            val field = ui.field("Search apps").center.y.let { it - 24f..it + 24f }
            val last = ui.lastRowBottom("Telegram", "Discord", "Apple Apps (macOS)", "Cloudflare", "Supabase", "Sentry", "Google Slides", "Google Sheets", "Google Docs")
            assertTrue("The field is above the keyboard ($keyboard): $field", field.endInclusive <= 892f - keyboard)
            assertTrue("The last row ($last) ends above the field ($field) with keyboard $keyboard", last <= field.start)
            ui.capture("search-keyboard-$keyboard")
        }
    }

    /** [computer] is an older one, which still sends GitHub. */
    @Test
    fun gitHubIsNoRowInTheList() = runTest {
        for (dark in listOf(false, true)) {
            val ui = show(computer { put("channels", JSONArray(listOf(Wire.channel("github", true), Wire.channel("slack", true)))) }, dark)
            ui.await("the apps") { ui.has("Notion") }
            ui.capture("apps-older-computer-${if (dark) "dark" else "light"}")
            assertTrue("Only Slack counts: ${ui.texts()}", ui.has("1 connected"))
            ui.type("Search apps", "github")
            ui.capture("apps-older-computer-search-${if (dark) "dark" else "light"}")
            assertFalse("${ui.texts()}", ui.has("GitHub") || ui.canClick("GitHub, Connected"))
        }
    }

    @Test
    fun channelsOpenTheirOwnPages() = runTest {
        val ui = show(computer())
        ui.await("the apps") { ui.has("Slack") }
        ui.scrollTo("Slack")
        ui.click("Slack, Connect")
        assertEquals(listOf(SettingsRoute.CHANNELS), opened)
        ui.type("Search apps", "github")
        assertFalse("GitHub is under Source Control: ${ui.texts()}", ui.has("GitHub") || ui.canClick("GitHub, Connect"))
    }

    @Test
    fun theSheetGoesBackOneStepAtATime() = runTest {
        val ui = show(computer(), sheet = true)
        ui.await("the apps") { ui.has("Gmail") }
        controller.open("gmail")
        ui.settle()
        ui.pressBack()
        assertTrue("Back to the list: ${ui.texts()}", ui.has("Connect apps") && opened.isEmpty())
        ui.click("Close")
        assertEquals(1, opened.size)
    }

    @Test
    fun nothingIsCutAtNarrowWidthsAndLargeText() = runTest {
        korean()
        for ((width, scale, dark) in listOf(Triple(360, 1f, false), Triple(360, 1.5f, true), Triple(412, 1f, true), Triple(412, 1.5f, false))) {
            RuntimeEnvironment.setQualifiers("+w${width}dp-h892dp")
            RuntimeEnvironment.setFontScale(scale)
            val signedOut = JSONArray().put(Wire.account("default", "default", needsSignIn = true))
            val live = computer(
                Wire.connector("google-calendar", "needs_auth", "needs_auth") { put("accounts", signedOut) }, Wire.connector("notion", "connected"), Wire.connector("linear", "connected", "degraded"),
            )
            val ui = show(live, dark)
            ui.await("the apps") { ui.has("Google Calendar") }
            val where = "$width dp at $scale"
            for (label in listOf("Google Calendar, 다시 로그인", "Linear, 재시도")) {
                val pill = ui.bounds(label)
                assertTrue("$label at $where: $pill", pill.right <= width && pill.height >= 48f)
            }
            for (words in listOf("다시 로그인", "컴퓨터에서 추가", "앱 연결", "메일을 읽고 답장 초안을 써요.")) assertFalse("$words is cut at $where", ui.isCut(words))
            ui.capture("connect-apps-${width}-${scale}-${if (dark) "dark" else "light"}")
            controller.connect(checkNotNull(controller.state.value.view.app("google-calendar")))
            ui.settle()
            val agree = ui.bounds("동의하고 연결")
            assertTrue("The consent button is on screen at $where: $agree", agree.right <= width && agree.bottom <= 892f)
            ui.capture("consent-${width}-${scale}-${if (dark) "dark" else "light"}")
        }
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
