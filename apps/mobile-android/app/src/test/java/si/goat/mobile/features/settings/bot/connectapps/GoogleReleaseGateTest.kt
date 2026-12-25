package si.goat.mobile.features.settings.bot.connectapps

import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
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
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.transport.fleetMachines
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.bot.ConnectorDetailsController
import si.goat.mobile.features.settings.bot.ConnectorOAuthReturns
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsSubScreen

/**
 * The release gate for Google apps: nothing on this phone starts a Google connection until the computer sends a consent fingerprint and
 * says that it deletes the data on disconnect, and until this app has the sheet that explains the deletion. Every other app works either way.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h5000dp")
class GoogleReleaseGateTest {
    private var screen: TestScreen? = null
    private val language = Locale.getDefault()
    private lateinit var controller: ConnectAppsController

    @Before fun english() = Locale.setDefault(Locale.ENGLISH)

    @After fun close() {
        screen?.close()
        Locale.setDefault(language)
    }

    private val google = listOf("gmail", "google-calendar", "google-drive", "google-docs", "google-sheets", "google-slides")

    /** What a computer can send that is not both conditions. */
    private val shut: Map<String, JSONObject.() -> Unit> = mapOf(
        "today's computer" to { },
        "only a fingerprint" to { put("googleAiTransfer", Wire.ruling()) },
        "only the deletion" to { put("googleDisconnectPurgeSupported", true) },
        "deletion said to be missing" to { googleOpen(); put("googleDisconnectPurgeSupported", false) },
        "deletion that is no yes or no" to { googleOpen(); put("googleDisconnectPurgeSupported", "true") },
        "a blank fingerprint" to { googleOpen(); put("googleAiTransfer", Wire.ruling(fingerprint = " ")) },
        "a ruling without a fingerprint" to { googleOpen(); put("googleAiTransfer", Wire.ruling(fingerprint = null)) },
    )

    private fun view(snapshot: JSONObject) = ConnectAppsProjection.project(appsWithPurgeSheet(snapshot), ConnectAppsLocal())

    private fun installed(state: String, change: JSONObject.() -> Unit = {}) = google.map { Wire.connector(it, state, change = change) }.toTypedArray()

    @Test
    fun allSixAreUnavailableUntilTheComputerSendsBoth() {
        val signedOut = JSONArray().put(Wire.account("default", "default", needsSignIn = true))
        val states = mapOf(
            "not installed" to emptyArray(), "never signed in" to installed("needs_auth"), "expired" to installed("expired"), "failed" to installed("failed"),
            "signing in" to installed("auth_in_progress"), "asks for approval" to installed("pending_approval"), "asks again" to installed("needs_reconsent"),
            "turned off" to installed("connected") { put("enabled", false) }, "account signed out" to installed("connected") { put("accounts", signedOut) },
        )
        for ((why, change) in shut) for ((state, connectors) in states) {
            val view = view(
                Wire.snapshot(*connectors) {
                    put("phoneCanInstallCatalog", true).put("recommendedIds", JSONArray(google + "notion"))
                    getJSONArray("catalog").let { all -> (0 until all.length()).map(all::getJSONObject) }.forEach { it.put("featured", true) }
                    change()
                },
            )
            for (id in google) {
                val app = checkNotNull(view.app(id)) { "$id is not listed" }
                val where = "$id, $why, $state"
                assertEquals(where, ConnectAppAction.UNAVAILABLE, app.action)
                assertTrue(where, app.unavailable && !app.canInstall && !app.needsOwnClient && !app.reconfirm)
            }
            assertEquals("$why, $state", listOf("notion"), view.recommendedIds)
            assertTrue("$why, $state", view.featuredIds.none { it in google })
            assertFalse("No dot asks for a sign-in that is not there ($why, $state)", view.showReauthDot)
        }
    }

    @Test
    fun anOlderCatalogDoesNotOpenThem() {
        for ((why, change) in shut) {
            val noCatalog = view(Wire.snapshot(*installed("needs_auth")) { remove("catalog"); change() })
            for (id in google) assertEquals("$id without a catalog, $why", ConnectAppAction.UNAVAILABLE, noCatalog.app(id)?.action)
            val byAddress = Wire.connector("work-mail", "needs_auth") {
                put("catalogPresetId", JSONObject.NULL)
                getJSONObject("spec").put("url", "https://gmailmcp.googleapis.com/mcp/v1")
            }
            assertEquals("Google by its address, $why", ConnectAppAction.UNAVAILABLE, view(Wire.snapshot(byAddress) { change() }).app("work-mail")?.action)
            assertTrue("The built-in recommendations, $why", view(Wire.snapshot { change() }).recommendedIds.none { it in google })
        }
    }

    @Test
    fun aGoogleAppThatIsConnectedStaysUntilThePersonLeavesIt() {
        val app = checkNotNull(view(Wire.snapshot(Wire.connector("gmail", "connected"))).app("gmail"))
        assertEquals(ConnectAppState.CONNECTED to ConnectAppAction.MANAGE, app.state to app.action)
        assertTrue("Its page offers no new sign-in", app.unavailable)
    }

    /** What this app ships: no sheet for the deletion, so a Google app is listed only for someone who has something to leave. */
    @Test
    fun theAppAsItShipsListsOnlyTheGoogleAppsInUse() {
        fun shipped(vararg connectors: JSONObject, change: JSONObject.() -> Unit = {}) =
            ConnectAppsProjection.project(LiveSettingsSuiteParsers.parseConnectorsSnapshot(Wire.snapshot(*connectors, change = change), null).apps, ConnectAppsLocal())
        fun ConnectAppsView.shows(id: String) = sections(ConnectAppsFilter()) { "" }.any { section -> section.apps.any { it.id == id } }
        val fresh = shipped()
        assertTrue("Not in the list, its topics or its search", google.none { fresh.shows(it) } && fresh.sections(ConnectAppsFilter(query = "google")) { "" }.isEmpty())
        assertTrue("Other apps stay", fresh.shows("notion") && fresh.shows("slack"))
        assertTrue("A newer computer changes nothing", google.none { shipped { googleOpen() }.shows(it) })
        val neverUsed = shipped(Wire.connector("gmail", "needs_auth"))
        assertFalse("Set up on the computer, never signed in", neverUsed.shows("gmail"))
        assertTrue("The connectors page still knows that it is shut", neverUsed.app("gmail")!!.let { it.unavailable && it.sharesGoogleData })
        for (health in listOf("degraded", "refused", "unreachable", "stopped")) assertTrue("Set up, and $health now", shipped(Wire.connector("gmail", "connected", health)).shows("gmail"))
        val connected = shipped(Wire.connector("gmail", "connected"))
        assertEquals(listOf("gmail"), google.filter { connected.shows(it) })
        assertEquals(ConnectAppAction.MANAGE, connected.app("gmail")?.action)
        val signedOut = JSONArray().put(Wire.account("default", "default", needsSignIn = true))
        for ((why, app) in mapOf(
            "signed out" to Wire.connector("gmail", "connected") { put("accounts", signedOut) },
            "turned off" to Wire.connector("gmail", "connected") { put("enabled", false) },
            "asks again" to Wire.connector("gmail", "needs_reconsent"),
        )) assertTrue(why, shipped(app).shows("gmail"))
        assertTrue("A request can be refused", shipped { put("pendingApprovals", JSONArray().put(approval)) }.shows("gmail"))
    }

    @Test
    fun bothTogetherOpenThem() {
        val open = view(Wire.snapshot(*installed("needs_auth")) { googleOpen() })
        for (id in google) assertEquals(id, ConnectAppAction.SET_UP, open.app(id)?.action)
        assertEquals("Google is recommended again", listOf("gmail", "google-calendar", "notion"), open.recommendedIds)
    }

    @Test
    fun theAppAsItShipsStaysShutWhenANewerComputerSendsBoth() {
        for (state in listOf("needs_auth", "expired", "failed", "pending_approval", "needs_reconsent")) {
            val snapshot = Wire.snapshot(*installed(state), Wire.connector("notion", "needs_auth", "needs_auth")) { googleOpen().put("phoneCanInstallCatalog", true) }
            val shipped = LiveSettingsSuiteParsers.parseConnectorsSnapshot(snapshot, null).apps
            assertTrue("Both fields are read", shipped.googleDisconnectPurgeSupported && shipped.aiTransfer?.fingerprint != null)
            assertFalse(state, shipped.googleConnectionsOpen)
            val view = ConnectAppsProjection.project(shipped, ConnectAppsLocal())
            for (id in google) assertEquals("$id, $state", ConnectAppAction.UNAVAILABLE, view.app(id)?.action)
            assertEquals("Other apps stay open", ConnectAppAction.SIGN_IN, view.app("notion")?.action)
        }
        assertTrue("A computer cannot say that this app has the sheet", !LiveSettingsSuiteParsers.parseConnectorsSnapshot(
            Wire.snapshot { googleOpen().put("googleDisconnectPurgeConfirmationUIImplemented", true) }, null,
        ).apps.googleConnectionsOpen)
    }

    @Test
    fun theAppAsItShipsSendsNothingToANewerComputer() = runTest {
        val live = LiveComputer(listOf("env-1" to "Mac Studio"), purgeSheet = false)
        live.snapshot = Wire.snapshot(Wire.connector("gmail", "needs_auth", "needs_auth"), Wire.connector("notion", "needs_auth", "needs_auth")) {
            googleOpen().put("phoneCanInstallCatalog", true).put("pendingApprovals", JSONArray().put(approval))
        }
        val ui = show(live)
        ui.await("the apps") { ui.has("Gmail") }
        for (id in google) {
            val app = checkNotNull(controller.state.value.view.app(id))
            assertEquals(id, ConnectAppAction.UNAVAILABLE, app.action)
            for (go in listOf(controller::act, controller::connect, controller::startSignIn, controller::openSetup, controller::reconsent)) go(app)
            controller.saveClientAndSignIn(app, "1.apps.googleusercontent.com", null)
            controller.decide(app, approve = true)
            controller.agree()
            runCurrent()
            ui.settle()
            val now = controller.state.value
            assertEquals("$id asks something", listOf(null, null), listOf(now.consentAppId, now.setupAppId))
        }
        val service = live.client.settingsSuite
        for (id in listOf(SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX + "gmail", "connector.approve.a1")) {
            assertTrue(id, service.apply(SettingsMutation.Act(id)) is M4CResult.Failure)
        }
        assertEquals("Nothing was sent", emptyList<String>(), live.requests.filter { it.first == "POST" }.map { it.second })
        controller.connect(checkNotNull(controller.state.value.view.app("notion")))
        ui.await("Notion's sign-in") { live.posts("/api/connectors/oauth/login").isNotEmpty() }
        assertEquals("notion", live.posts("/api/connectors/oauth/login").single().getString("server"))
    }

    @Test
    fun theScreenAsItShipsFitsOnNarrowPhonesInLightAndDark() = runTest {
        for (width in listOf(360, 412)) for (dark in listOf(false, true)) {
            RuntimeEnvironment.setQualifiers("+w${width}dp-h892dp-xhdpi")
            val live = LiveComputer(listOf("env-1" to "Mac Studio"), purgeSheet = false)
            live.snapshot = Wire.snapshot(Wire.connector("notion", "connected"), Wire.connector("linear", "needs_auth", "needs_auth")) { googleOpen().put("phoneCanInstallCatalog", true) }
            val ui = show(live, dark)
            ui.await("the apps") { ui.has("Linear") }
            val signIn = ui.bounds("Linear, Sign in")
            assertTrue("Linear's button at $width dp: $signIn", signIn.right <= width && signIn.height >= 48f)
            assertFalse("A Google app offers a button: ${ui.texts()}", ui.canClick("Gmail, Set up") || ui.canClick("Gmail, Connect"))
            ui.capture("shipped-apps-$width-${if (dark) "dark" else "light"}")
            ui.type("Search apps", "Google")
            assertFalse("An app nobody can connect is not offered: ${ui.texts()}", ui.has("Gmail") || ui.has("Not available yet"))
            ui.capture("shipped-google-$width-${if (dark) "dark" else "light"}")
        }
    }

    @Test
    fun everyOtherAppIsTheSameEitherWay() {
        val others = listOf("notion", "linear", "sentry", "supabase", "cloudflare").map { Wire.connector(it, "needs_auth", "needs_auth") }.toTypedArray()
        val open = view(Wire.snapshot(*others) { googleOpen() }).apps.filter { it.id !in google }
        for ((why, change) in shut) assertEquals(why, open, view(Wire.snapshot(*others) { change() }).apps.filter { it.id !in google })
        for (id in listOf("notion", "linear", "sentry", "supabase", "cloudflare")) assertEquals(id, ConnectAppAction.SIGN_IN, open.first { it.id == id }.action)
        for (id in listOf("slack", "discord", "telegram")) assertEquals(id, ConnectAppAction.CONNECT, open.first { it.id == id }.action)
    }

    private fun TestScope.show(computer: LiveComputer, dark: Boolean = false): TestScreen {
        computer.attach(this)
        controller = ConnectAppsController(LiveConnectAppsSource.of(computer.client), CoroutineScope(backgroundScope.coroutineContext + UnconfinedTestDispatcher(testScheduler)))
        controller.machinesChanged(computer.client.workspace.value.fleetMachines(), "env-1")
        screen?.close()
        return TestScreen(dark) { ConnectAppsScreen(controller, onClose = {}, onOpenSettings = {}) }.also { screen = it }
    }

    private fun computer(vararg connectors: JSONObject, change: JSONObject.() -> Unit = {}) =
        LiveComputer(listOf("env-1" to "Mac Studio")).also { it.snapshot = Wire.snapshot(*connectors, change = change) }

    private val approval = JSONObject().put("kind", "install_preview").put("approvalId", "a1").put("approvalHash", "h1").put("connectorId", "gmail").put("displayName", "Gmail")

    @Test
    fun theScreenSaysNotAvailableYetAndNoWayAroundSendsAnything() = runTest {
        Locale.setDefault(Locale.KOREAN)
        RuntimeEnvironment.setQualifiers("+ko")
        val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth"), Wire.connector("notion", "needs_auth", "needs_auth")) {
            put("phoneCanInstallCatalog", true).put("ownClientIds", JSONArray().put("google-calendar")).put("pendingApprovals", JSONArray().put(approval))
        }
        val ui = show(live)
        ui.await("the apps") { ui.has("Google Calendar") }
        ui.type("앱 검색", "구글 캘린더")
        assertTrue("${ui.texts()}", ui.has("아직 지원하지 않음") && !ui.has("Google 클라이언트 설정 필요"))
        ui.capture("google-unavailable-ko")
        for (id in listOf("google-calendar", "gmail", "google-drive")) {
            val app = checkNotNull(controller.state.value.view.app(id))
            val ways = listOf<Pair<String, () -> Unit>>(
                "act" to { controller.act(app) }, "connect" to { controller.connect(app) }, "sign in" to { controller.startSignIn(app) }, "set up" to { controller.openSetup(app) },
                "save a client" to { controller.saveClientAndSignIn(app, "1.apps.googleusercontent.com", null) }, "allow again" to { controller.reconsent(app) },
                "approve" to { controller.decide(app, approve = true) }, "finish" to { controller.finishSignIn(app, "https://pc.example/callback?code=1") },
                "agree" to { controller.agree() }, "paid key" to { controller.confirmPaidKey() },
                "from another page" to { controller.request(id, ownClient = true); controller.refresh() },
            )
            for ((way, go) in ways) {
                go()
                runCurrent()
                ui.settle()
                val now = controller.state.value
                assertEquals("$way on $id sent something", emptyList<String>(), live.requests.filter { it.first == "POST" }.map { it.second })
                assertEquals("$way on $id asks something", listOf(null, null), listOf(now.consentAppId, now.setupAppId))
            }
            controller.open(id)
            ui.settle()
            for (label in listOf("로그인", "연결", "설정하기", "다시 로그인", "재시도", "내 로그인 클라이언트 사용", "Google 클라이언트 변경", "승인 후 설치")) assertFalse("The page of $id offers $label: ${ui.texts()}", ui.canClick(label))
            controller.back()
        }
        controller.decide(checkNotNull(controller.state.value.view.app("gmail")), approve = false)
        runCurrent()
        ui.settle()
        assertFalse("A no can always be said", live.posts("/api/connectors/approvals/approve").single().getBoolean("approve"))
        controller.connect(checkNotNull(controller.state.value.view.app("notion")))
        ui.await("Notion's sign-in") { live.posts("/api/connectors/oauth/login").isNotEmpty() }
        assertEquals("notion", live.posts("/api/connectors/oauth/login").single().getString("server"))
    }

    @Test
    fun theGateOpensByItselfAndTheWholeConsentFollows() = runTest {
        val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth"))
        val ui = show(live)
        ui.await("the apps") { ui.has("Google Calendar") }
        assertTrue("${ui.texts()}", ui.has("Not available yet") && !ui.canClick("Google Calendar, Set up"))
        live.snapshot.googleOpen()
        live.snapshot.put("googleAiTransfer", Wire.ruling(provider = "claudeAgent", fingerprint = "claude-max"))
        controller.refresh()
        ui.await("the way in") { ui.canClick("Google Calendar, Set up") }
        ui.click("Google Calendar, Set up")
        assertTrue("${ui.texts()}", ui.has("Send Google data to Claude?"))
        val box = "I turned off the training setting and agree to the transfer."
        assertEquals("The box of a personal Claude plan starts empty", false, ui.isChecked(box))
        assertFalse(ui.canClick("Agree and connect"))
        ui.click(box)
        ui.click("Agree and connect")
        ui.type("Client ID", "1.apps.googleusercontent.com")
        ui.click("Save and sign in")
        ui.await("the sign-in") { live.posts("/api/connectors/oauth/login").isNotEmpty() }
        val yes = live.posts("/api/connectors/google-ai-transfer/consent").single()
        assertEquals("google-calendar" to "claude-max", yes.getString("connectorId") to yes.getString("fingerprint"))
    }

    @Test
    fun aGateThatShutsWhileTheQuestionIsOpenEndsIt() = runTest {
        val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth")) { googleOpen() }
        val ui = show(live)
        ui.await("the way in") { ui.canClick("Google Calendar, Set up") }
        ui.click("Google Calendar, Set up")
        assertTrue("${ui.texts()}", ui.has("Send Google data to"))
        live.snapshot.put("googleDisconnectPurgeSupported", false)
        controller.refresh()
        ui.await("the end of the question") { !ui.has("Send Google data to") }
        controller.agree()
        ui.settle()
        assertNull(controller.state.value.consentAppId)
        assertTrue(live.requests.none { it.first == "POST" })
    }

    @Test
    fun aBotWithoutAFingerprintOfItsOwnKeepsTheGateShut() = runTest {
        val live = computer(Wire.connector("google-calendar", "needs_auth", "needs_auth")) {
            googleOpen()
            put("googleAiTransferPerBot", JSONObject().put("goat", Wire.ruling(fingerprint = null)))
        }
        val ui = show(live)
        live.useAi("codex", plan = "plus")
        ui.await("the apps") { ui.has("Google Calendar") }
        controller.refresh()
        ui.await("the ruling of the bot") { ui.has("Not available yet") && !ui.canClick("Google Calendar, Set up") }
        controller.connect(checkNotNull(controller.state.value.view.app("google-calendar")))
        ui.settle()
        assertNull("No yes that the computer could not keep", controller.state.value.consentAppId)
        assertTrue(live.requests.none { it.first == "POST" })
    }

    @Test
    fun theConnectorsPageOffersNothingForGoogleEither() = runTest {
        val live = computer(
            Wire.connector("gmail", "needs_auth", "needs_auth"), Wire.connector("google-drive", "connected") { put("enabled", false) }, Wire.connector("google-docs", "needs_reconsent", "needs_reconsent"),
        ) { put("pendingApprovals", JSONArray().put(approval)) }
        live.attach(this)
        val ui = TestScreen { SettingsSubScreen(viewModel = live.viewModel, route = SettingsRoute.CONNECTORS, actions = SettingsActions({ true }, {}, {})) }.also { screen = it }
        ui.await("the connectors") { ui.has("INSTALLED CONNECTORS (3)") }
        assertTrue("${ui.texts()}", ui.has("Not available yet"))
        for (label in listOf("Sign in", "Re-authenticate", "Set up Google client", "Enable", "Approve", "Approve & install")) assertFalse("$label: ${ui.texts()}", ui.canClick(label))
        assertTrue("What is there can be turned off, and a request refused", ui.canClick("Disable") && ui.canClick("Deny"))
        val service = live.client.settingsSuite
        for (id in listOf(
            SettingsControlIds.CONNECTOR_TOGGLE_PREFIX + "google-drive", SettingsControlIds.CONNECTOR_RECONSENT_PREFIX + "google-docs",
            SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX + "gmail", "connector.approve.a1",
        )) {
            val answer = service.apply(SettingsMutation.Act(id))
            assertTrue("$id: $answer", answer is M4CResult.Failure)
        }
        assertEquals("Nothing was sent", emptyList<String>(), live.requests.filter { it.first == "POST" }.map { it.second })
        assertTrue(service.apply(SettingsMutation.Act("connector.deny.a1")) is M4CResult.Success)
    }

    @Test
    fun aPastedGoogleReturnIsNotSentFromTheConnectorsPage() = runTest {
        val google = "http://127.0.0.1:1/callback?state=s&code=c&scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fgmail.readonly"
        val bare = "http://127.0.0.1:1/callback?state=s&code=c"
        val linear = Wire.connector("linear", "needs_auth", "needs_auth")
        val gmail = Wire.connector("gmail", "needs_auth", "needs_auth")
        // Without Google's names an address says nothing about its app, so it goes out only where it cannot be Google's.
        for ((address, connectors, isSent) in listOf(
            Triple(google, listOf(linear), false), Triple(bare, listOf(linear), true), Triple(bare, listOf(linear, gmail), false),
            Triple("$bare&iss=https%3A%2F%2Flinear.app", listOf(linear, gmail), true),
        )) {
            val live = computer(*connectors.toTypedArray())
            live.attach(this)
            screen?.close()
            val ui = TestScreen { SettingsSubScreen(viewModel = live.viewModel, route = SettingsRoute.CONNECTORS, actions = SettingsActions({ true }, {}, {})) }.also { screen = it }
            ui.await("the connectors") { ui.has("INSTALLED CONNECTORS (${connectors.size})") }
            ui.click("Sign-in page did not load?")
            ui.type("Address from the browser", address)
            ui.click("Complete sign-in")
            ui.settle()
            assertEquals("$address with ${connectors.size}", isSent, live.posts("/api/connectors/oauth/complete").isNotEmpty())
        }
    }

    @Test
    fun aSignInOfThisPhoneCanAlwaysBeFinishedByHand() = runTest {
        ConnectorOAuthReturns.resetForTests()
        val live = computer(Wire.connector("notion", "needs_auth", "needs_auth"), Wire.connector("gmail", "needs_auth", "needs_auth"))
        val ui = show(live)
        ui.await("the apps") { ui.has("Notion") }
        val notion = checkNotNull(controller.state.value.view.app("notion"))
        val complete = { live.posts("/api/connectors/oauth/complete").size }
        controller.finishSignIn(notion, "http://127.0.0.1:1/callback?state=st-1&code=c")
        ui.settle()
        assertEquals("Nobody here started it, and it could be Gmail's", 0, complete())
        assertTrue("${ui.texts()}", ui.has("Finish this sign-in on the computer, or start it again here."))
        assertTrue(live.client.settingsSuite.apply(SettingsMutation.CompleteConnectorOAuth("st-1", "c")) is M4CResult.Failure)
        controller.connect(notion)
        ui.await("Notion's sign-in") { live.posts("/api/connectors/oauth/login").isNotEmpty() }
        ui.settle()
        assertTrue(ConnectorOAuthReturns.offer("goat2://oauth/connector-callback?state=st-1&result=error"))
        controller.finishSignIn(notion, "http://127.0.0.1:1/callback?state=st-1&code=c")
        ui.await("the pasted address") { complete() == 1 }
        ConnectorOAuthReturns.resetForTests(restart = true)
        controller.finishSignIn(notion, "http://127.0.0.1:1/callback?state=st-1&code=c")
        ui.await("the pasted address after Android closed the app") { complete() == 2 }
        val file = RuntimeEnvironment.getApplication().getSharedPreferences("goat2_connector_sign_ins", android.content.Context.MODE_PRIVATE)
        assertTrue("No state on disk", file.all.size == 1 && file.all.none { (key, value) -> "st-1" in key || "st-1" in "$value" })
        file.edit().putLong(file.all.keys.single(), 1L).apply()
        assertFalse("Not for longer than the computer waits", ConnectorOAuthReturns.isOwn("st-1"))
        ConnectorOAuthReturns.resetForTests()
    }

    @Test
    fun leavingAGoogleAppIsLeftToTheComputerOnceItDeletesTheData() = runTest {
        val account = JSONArray().put(Wire.account("default", "default")).put(Wire.account("work", "Work"))
        for ((deletes, sheet) in listOf(true to false, true to true, false to false)) {
            val live = LiveComputer(listOf("env-1" to "Mac Studio"), purgeSheet = sheet)
            live.snapshot = Wire.snapshot(Wire.connector("gmail", "connected") { put("accounts", account) }, Wire.connector("notion", "connected") { put("accounts", account) }) {
                if (deletes) googleOpen()
            }
            val ui = show(live)
            ui.await("the apps") { ui.has("Gmail") }
            val where = "deletes $deletes, sheet $sheet"
            val leftToComputer = deletes && !sheet
            val gmail = checkNotNull(controller.state.value.view.app("gmail"))
            controller.open("gmail")
            ui.settle()
            assertEquals(where, !leftToComputer, ui.canClick("Disconnect") && ui.canClick("Sign out"))
            assertEquals(where, leftToComputer, ui.has("also deletes its data on the computer"))
            val service = live.client.settingsSuite
            if (leftToComputer) {
                controller.signOut(gmail)
                controller.disconnect(gmail)
                assertTrue(where, service.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_SIGN_OUT_PREFIX + "gmail")) is M4CResult.Failure)
                val details = ConnectorDetailsController(service as LiveSettingsSuiteService, "env-1", this) {}
                details.changeAccount("gmail", ConnectorDetailsController.REMOVE_ACCOUNT, "work")
                runCurrent()
                ui.settle()
                assertEquals("Nothing was sent", emptyList<String>(), live.requests.filter { it.first == "POST" }.map { it.second })
                assertTrue("${details.errors}", details.errors.getValue("gmail.accounts").contains("on the computer"))
            }
            controller.signOut(checkNotNull(controller.state.value.view.app("notion")))
            ui.await("Notion's sign-out") { live.posts("/api/connectors/oauth/revoke").any { it.getString("server") == "notion" } }
        }
    }
}
