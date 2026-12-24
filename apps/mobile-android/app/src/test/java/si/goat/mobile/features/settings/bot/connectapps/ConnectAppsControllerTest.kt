package si.goat.mobile.features.settings.bot.connectapps

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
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
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.SettingsConnectorApproval
import si.goat.mobile.features.settings.bot.ConnectorOAuthOutcome

/** What Connect apps does, call by call, and above all what it never does without a clear yes. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ConnectAppsControllerTest {
    private class FakeSource : ConnectAppsSource {
        val calls = mutableListOf<String>()
        val snapshots = mutableMapOf<String, JSONObject>()
        val loads = mutableMapOf<String, ConnectAppsLoad>()
        val waits = mutableMapOf<String, CompletableDeferred<Unit>>()
        val results = mutableMapOf<String, ConnectAppsResult>()
        val callWaits = mutableMapOf<String, CompletableDeferred<Unit>>()
        /** The accounts that sign-ins were for, and the browsers that opened. */
        val accounts = mutableListOf<String?>()
        var browsers = 0
        /** What the computer changes when it accepts a call. */
        var onCall: (String) -> Unit = {}

        override suspend fun load(machineId: String): ConnectAppsLoad {
            // The answer comes even though nobody waits any more, as it can over a real connection.
            withContext(NonCancellable) { waits[machineId]?.await() }
            return loads[machineId] ?: ConnectAppsLoad.Ready(appsWithPurgeSheet(snapshots[machineId] ?: Wire.snapshot()))
        }

        private suspend fun call(name: String): ConnectAppsResult {
            calls += name
            callWaits[name.substringBefore(':')]?.await()
            return (results[name.substringBefore(':')] ?: ConnectAppsResult.Done).also { if (it == ConnectAppsResult.Done) onCall(name) }
        }

        override suspend fun install(machineId: String, presetId: String) = call("install:$machineId:$presetId")
        override suspend fun signIn(machineId: String, connectorId: String, accountId: String?, stillWanted: () -> Boolean): ConnectAppsResult {
            accounts += accountId
            return call("signIn:$machineId:$connectorId").also { if (it == ConnectAppsResult.Done && stillWanted()) browsers++ }
        }
        override suspend fun signOut(machineId: String, connectorId: String, accountId: String?) = call("signOut:$machineId:$connectorId")
        override suspend fun setEnabled(machineId: String, connectorId: String, enabled: Boolean) = call("enabled:$machineId:$connectorId:$enabled")
        override suspend fun reconsent(machineId: String, connectorId: String, surfaceHash: String) = call("reconsent:$machineId:$connectorId:$surfaceHash")
        override suspend fun decide(machineId: String, approval: SettingsConnectorApproval, approve: Boolean) = call("decide:$machineId:${approval.id}:$approve")
        override suspend fun saveClient(machineId: String, connectorId: String, clientId: String, clientSecret: String?) =
            call("saveClient:$machineId:$connectorId:$clientId:${clientSecret.orEmpty()}")
        override suspend fun finishSignIn(machineId: String, address: String) = call("finish:$machineId:$address")

        override suspend fun recordConsent(machineId: String, connectorId: String, fingerprint: String, consented: Boolean) = call("consent:$machineId:$connectorId:$fingerprint:$consented")
        override suspend fun attestPaidKey(machineId: String, providerInstanceId: String, fingerprint: String) = call("paidKey:$machineId:$providerInstanceId:$fingerprint")

        var ai = AiRecipient()
        val agreed = mutableMapOf<String, String>()
        override fun aiRecipient(machineId: String) = ai
        override fun agreedFingerprint(machineId: String, appId: String) = agreed["$machineId/$appId"]
        override fun rememberAgreed(machineId: String, appId: String, fingerprint: String?) {
            if (fingerprint == null) agreed.remove("$machineId/$appId") else agreed["$machineId/$appId"] = fingerprint
        }
    }

    private val source = FakeSource()
    private val machines = listOf(FleetMachine("m1", "Mac Studio", FleetStatus.ONLINE), FleetMachine("m2", "MacBook", FleetStatus.ONLINE))

    private fun TestScope.controller(vararg connectors: JSONObject, change: JSONObject.() -> Unit = {}): ConnectAppsController {
        source.snapshots["m1"] = Wire.snapshot(*connectors) {
            openGate()
            change()
        }
        return ConnectAppsController(source, backgroundScope).also {
            it.machinesChanged(machines, "m1")
            it.refresh()
            runCurrent()
        }
    }

    private fun ConnectAppsController.app(id: String) = checkNotNull(state.value.view.app(id))
    private fun TestScope.press(controller: ConnectAppsController, id: String) {
        controller.act(controller.app(id))
        runCurrent()
    }

    private fun TestScope.agree(controller: ConnectAppsController) {
        controller.agree()
        runCurrent()
    }

    private val calendar get() = Wire.connector("google-calendar", "needs_auth", "needs_auth")

    /** The computer rules on every AI in use here: the general ruling is for ChatGPT, the others go by provider entry. */
    private fun JSONObject.openGate() {
        put("googleAiTransfer", Wire.ruling(fingerprint = "openai-plus"))
        googleOpen()
        put(
            "googleAiTransferPerProvider",
            JSONObject().put("openai-pro", Wire.ruling(fingerprint = "openai-pro")).put("claude-max", Wire.ruling(fingerprint = "claude-max", provider = "claude"))
                .put("gemini-free", Wire.ruling("free_gemini_blocked", "gemini-free", "antigravity")).put("gemini", Wire.ruling(fingerprint = "gemini", provider = "antigravity"))
                .put("local", Wire.ruling("local_only", "local", "ollama")),
        )
    }

    /** The bot moved to the provider entry [name] of [openGate]. */
    private fun ai(name: String) = AiRecipient(providerInstanceId = name)

    private fun managed(): JSONObject.() -> Unit = {
        openGate()
        val catalog = getJSONArray("catalog")
        (0 until catalog.length()).map(catalog::getJSONObject).filter { it.getString("category") == "google_workspace" }.forEach { it.put("managedOauthClient", true) }
    }

    @Test
    fun googleNeverOpensBeforeTheYes() = runTest {
        val controller = controller(calendar, change = managed())
        press(controller, "google-calendar")
        assertEquals("google-calendar", controller.state.value.consentAppId)
        assertTrue("Nothing was sent: ${source.calls}", source.calls.isEmpty())
        controller.declineConsent()
        runCurrent()
        assertNull(controller.state.value.consentAppId)
        assertTrue("No means no: ${source.calls}", source.calls.isEmpty())
        assertEquals("The app is as it was", ConnectAppState.NOT_CONNECTED, controller.app("google-calendar").state)
        press(controller, "google-calendar")
        assertTrue("Back means no too", controller.back())
        assertTrue(source.calls.isEmpty() && controller.state.value.consentAppId == null)
        agree(controller)
        assertTrue("A yes counts only while the question is open", source.calls.isEmpty())
        press(controller, "google-calendar")
        agree(controller)
        assertEquals(listOf("consent:m1:google-calendar:openai-plus:true", "signIn:m1:google-calendar"), source.calls)
    }

    @Test
    fun noOtherWayGoesAroundTheYes() = runTest {
        val controller = controller(calendar, change = managed())
        val app = controller.app("google-calendar")
        controller.startSignIn(app)
        runCurrent()
        assertTrue("${source.calls}", source.calls.isEmpty())
        assertEquals("google-calendar", controller.state.value.consentAppId)
        controller.declineConsent()
        controller.saveClientAndSignIn(app, "1.apps.googleusercontent.com", null)
        runCurrent()
        assertFalse("${source.calls}", source.calls.any { it.startsWith("signIn") })
        controller.declineConsent()
        controller.request("google-calendar", ownClient = false)
        controller.refresh()
        runCurrent()
        assertEquals("google-calendar", controller.state.value.consentAppId)
        assertFalse(source.calls.any { it.startsWith("signIn") })
    }

    @Test
    fun theYesHoldsForOneConnectionAndIsAskedAgainForTheNext() = runTest {
        val controller = controller(calendar, change = managed())
        press(controller, "google-calendar")
        source.results["signIn"] = ConnectAppsResult.NoBrowser
        agree(controller)
        source.results.clear()
        press(controller, "google-calendar")
        assertNull("The same attempt is not asked twice", controller.state.value.consentAppId)
        assertEquals(2, source.calls.count { it == "signIn:m1:google-calendar" })
        source.snapshots["m1"] = Wire.snapshot(Wire.connector("google-calendar", "connected") { put("accounts", JSONArray().put(Wire.account("default", "default"))) }, change = managed())
        controller.signInReturned(ConnectorOAuthOutcome.OK)
        runCurrent()
        assertEquals(ConnectAppState.CONNECTED, controller.app("google-calendar").state)
        source.onCall = { if (it.startsWith("enabled")) source.snapshots.getValue("m1").getJSONArray("connectors").getJSONObject(0).put("enabled", it.endsWith("true")) }
        controller.disconnect(controller.app("google-calendar"))
        runCurrent()
        assertEquals(listOf("signOut:m1:google-calendar", "consent:m1:google-calendar:openai-plus:false", "enabled:m1:google-calendar:false"), source.calls.takeLast(3))
        source.calls.clear()
        press(controller, "google-calendar")
        assertEquals("Connecting again asks again", "google-calendar", controller.state.value.consentAppId)
        assertTrue(source.calls.isEmpty())
    }

    @Test
    fun anotherProviderAccountOrPlanAsksAgain() = runTest {
        val connected = Wire.connector("google-calendar", "connected") { put("accounts", JSONArray().put(Wire.account("default", "default"))) }
        val controller = controller(connected, change = managed())
        assertFalse("Connected elsewhere, so the phone has nothing to compare", controller.app("google-calendar").reconfirm)
        source.agreed["m1/google-calendar"] = "openai-plus"
        controller.refresh()
        runCurrent()
        assertFalse(controller.app("google-calendar").reconfirm)
        source.ai = ai("openai-pro")
        controller.refresh()
        runCurrent()
        val app = controller.app("google-calendar")
        assertTrue(app.reconfirm)
        assertEquals(ConnectAppState.CONNECTED to ConnectAppAction.REVIEW, app.state to app.action)
        press(controller, "google-calendar")
        controller.declineConsent()
        assertTrue("No keeps asking", controller.app("google-calendar").reconfirm)
        press(controller, "google-calendar")
        agree(controller)
        assertFalse(controller.app("google-calendar").reconfirm)
        assertEquals("openai-pro", source.agreed["m1/google-calendar"])
        assertEquals("The connection itself is untouched", listOf("consent:m1:google-calendar:openai-pro:true"), source.calls)
        source.ai = ai("claude-max")
        source.snapshots.getValue("m1").put("googleDisconnectPurgeSupported", false)
        controller.refresh()
        runCurrent()
        assertFalse("A gate that is shut asks for no new yes", controller.app("google-calendar").reconfirm)
    }

    @Test
    fun anAiThePhoneDoesNotKnowYetFollowsTheGeneralRuling() = runTest {
        val controller = controller(Wire.connector("google-calendar", "connected"), change = managed())
        source.agreed["m1/google-calendar"] = "openai-plus"
        controller.refresh()
        runCurrent()
        assertFalse("The yes is for the general ruling", controller.app("google-calendar").reconfirm)
        source.agreed["m1/google-calendar"] = "openai-pro"
        controller.refresh()
        runCurrent()
        assertTrue("The computer rules on another AI than the one agreed to", controller.app("google-calendar").reconfirm)
    }

    @Test
    fun aGateThatShutsDuringACallStopsWhatComesNext() = runTest {
        val off = Wire.connector("google-calendar", "connected") { put("enabled", false) }
        for ((slow, connector) in listOf("consent" to off, "consent" to calendar, "signIn" to calendar)) {
            source.calls.clear()
            source.browsers = 0
            val gate = CompletableDeferred<Unit>().also { source.callWaits[slow] = it }
            val controller = controller(connector, change = managed())
            press(controller, "google-calendar")
            agree(controller)
            source.snapshots.getValue("m1").put("googleDisconnectPurgeSupported", false)
            controller.refresh()
            runCurrent()
            gate.complete(Unit)
            runCurrent()
            source.callWaits.clear()
            val case = "$slow of ${connector.getString("onboardingState")}"
            assertFalse("$case turned it on: " + source.calls, source.calls.any { it.startsWith("enabled") })
            assertEquals("$case opened a browser", 0, source.browsers)
            assertEquals(case, ConnectAppState.NOT_CONNECTED to ConnectAppAction.UNAVAILABLE, controller.app("google-calendar").let { it.state to it.action })
            assertEquals(case, listOf(null, null, null), controller.state.value.let { listOf(it.consentAppId, it.setupAppId, it.busyAppId) })
        }
    }

    @Test
    fun aYesForOneAiIsNoneForAnother() = runTest {
        val controller = controller(calendar, change = managed())
        press(controller, "google-calendar")
        source.ai = ai("claude-max")
        agree(controller)
        assertTrue("${source.calls}", source.calls.isEmpty())
        assertEquals("The question names the new one", "Claude", controller.state.value.consentRecipient?.aiName)
        agree(controller)
        assertEquals(listOf("consent:m1:google-calendar:claude-max:true", "signIn:m1:google-calendar"), source.calls)
        assertEquals("claude-max", source.agreed["m1/google-calendar"])
        controller.disconnect(controller.app("google-calendar"))
        runCurrent()
        assertNull(source.agreed["m1/google-calendar"])
    }

    @Test
    fun freeGeminiCannotBeAgreedTo() = runTest {
        val controller = controller(calendar, change = managed())
        source.ai = ai("gemini-free")
        press(controller, "google-calendar")
        agree(controller)
        assertTrue("${source.calls}", source.calls.isEmpty())
        assertEquals(AiTransferBranch.BLOCKED, controller.state.value.consentRecipient?.branch)
        controller.declineConsent()
        source.ai = ai("gemini")
        source.results["signIn"] = ConnectAppsResult.Blocked(AiBlockReason.PROVIDER_TRAINING)
        press(controller, "google-calendar")
        agree(controller)
        assertEquals("The computer's word counts", AiTransferBranch.BLOCKED, controller.state.value.consentRecipient?.branch)
        assertEquals(ConnectAppState.NOT_CONNECTED, controller.app("google-calendar").state)
    }

    private fun ruling(policy: String, fingerprint: String? = "fp-1", change: JSONObject.() -> Unit = {}) =
        JSONObject().put("policy", policy).put("providerId", "codex").put("planTier", "team").put("accountId", "digest-that-stays-hidden").put("fingerprint", fingerprint).apply(change)

    @Test
    fun theComputersRulingWinsAndHearsTheYesBeforeTheBrowserOpens() = runTest {
        val controller = controller(calendar) {
            managed()(this)
            put("googleAiTransfer", ruling("commercial_or_api_confirm"))
        }
        press(controller, "google-calendar")
        assertEquals(AiTransferBranch.COMMERCIAL_OR_API_CONFIRM, controller.state.value.consentRecipient?.branch)
        assertTrue(source.calls.isEmpty())
        agree(controller)
        assertEquals(listOf("consent:m1:google-calendar:fp-1:true", "signIn:m1:google-calendar"), source.calls)
        assertEquals("fp-1", source.agreed["m1/google-calendar"])
    }

    @Test
    fun aRefusedOrOutdatedYesOpensNothing() = runTest {
        for (result in listOf(ConnectAppsResult.Refused("no"), ConnectAppsResult.Offline)) {
            source.calls.clear()
            source.results["consent"] = result
            val controller = controller(calendar) {
                managed()(this)
                put("googleAiTransfer", ruling("personal_plan_confirm"))
            }
            press(controller, "google-calendar")
            agree(controller)
            assertFalse("$result: ${source.calls}", source.calls.any { it.startsWith("signIn") })
        }
        source.calls.clear()
        source.results["consent"] = ConnectAppsResult.Stale
        val controller = controller(calendar) {
            managed()(this)
            put("googleAiTransfer", ruling("personal_plan_confirm"))
        }
        press(controller, "google-calendar")
        source.snapshots.getValue("m1").put("googleAiTransfer", ruling("personal_plan_confirm", "fp-2") { put("providerId", "claude") })
        agree(controller)
        assertFalse(source.calls.any { it.startsWith("signIn") })
        assertEquals("The new provider is asked about", "Claude" to "fp-2", controller.state.value.consentRecipient?.let { it.aiName to it.fingerprint })
        source.results.clear()
        agree(controller)
        assertEquals(listOf("consent:m1:google-calendar:fp-2:true", "signIn:m1:google-calendar"), source.calls.takeLast(2))
    }

    @Test
    fun theRulingForTheBotComesBeforeTheGeneralOne() = runTest {
        source.ai = source.ai.copy(botId = "goat", providerInstanceId = "codex:work")
        val controller = controller(calendar) {
            managed()(this)
            put("googleAiTransfer", ruling("commercial_or_api_confirm"))
            put("googleAiTransferPerBot", JSONObject().put("goat", ruling("personal_plan_confirm", "fp-bot")).put("other", ruling("free_gemini_blocked")))
        }
        press(controller, "google-calendar")
        assertEquals(AiTransferBranch.PERSONAL_PLAN_CONFIRM to "fp-bot", controller.state.value.consentRecipient?.let { it.branch to it.fingerprint })
    }

    @Test
    fun aRulingForTheBotsProviderComesBeforeTheGeneralOne() = runTest {
        source.ai = source.ai.copy(botId = "goat", providerInstanceId = "codex:work")
        val controller = controller(calendar) {
            managed()(this)
            put("googleAiTransfer", ruling("commercial_or_api_confirm"))
            put("googleAiTransferPerProvider", JSONObject().put("codex:work", ruling("personal_plan_confirm", "fp-provider")).put("live-voice:openai", ruling("free_gemini_blocked")))
        }
        press(controller, "google-calendar")
        assertEquals("fp-provider", controller.state.value.consentRecipient?.fingerprint)
    }

    @Test
    fun aPaidGeminiKeyIsConfirmedFirstAndThenStillAskedAbout() = runTest {
        source.ai = AiRecipient(AiTransferBranch.PERSONAL_PLAN_CONFIRM, "Gemini", "Google", fingerprint = "local", providerInstanceId = "antigravity")
        val blocked = ruling("free_gemini_blocked", "key-1") { put("providerId", "antigravity").put("providerInstanceId", "antigravity:work").put("reason", "gemini_api_key_unverified_billing") }
        val controller = controller(calendar) {
            managed()(this)
            put("googleAiTransfer", blocked)
        }
        press(controller, "google-calendar")
        controller.confirmPaidKey()
        runCurrent()
        assertTrue("An older computer takes no word for it", source.calls.isEmpty())
        blocked.put("canAttestPaidGeminiKey", true)
        controller.declineConsent()
        controller.refresh()
        runCurrent()
        press(controller, "google-calendar")
        assertTrue(controller.state.value.consentRecipient!!.canAttestPaidKey)
        agree(controller)
        assertTrue("The word about the key cannot be skipped", source.calls.isEmpty())
        source.onCall = { if (it.startsWith("paidKey")) blocked.put("policy", "commercial_or_api_confirm").put("paidGeminiKeyAttested", true) }
        controller.confirmPaidKey()
        runCurrent()
        assertEquals(listOf("paidKey:m1:antigravity:work:key-1"), source.calls)
        assertEquals("The transfer itself is still a question", AiTransferBranch.COMMERCIAL_OR_API_CONFIRM, controller.state.value.consentRecipient?.branch)
        agree(controller)
        assertEquals(listOf("consent:m1:google-calendar:key-1:true", "signIn:m1:google-calendar"), source.calls.drop(1))
    }

    @Test
    fun aSavedClientSkipsTheSetup() = runTest {
        val controller = controller(calendar) { put("ownClientIds", JSONArray().put("google-calendar")) }
        press(controller, "google-calendar")
        agree(controller)
        assertNull(controller.state.value.setupAppId)
        assertEquals(listOf("consent:m1:google-calendar:openai-plus:true", "signIn:m1:google-calendar"), source.calls)
    }

    @Test
    fun aNoOnTheProvidersPageIsNoFailure() = runTest {
        val controller = controller(Wire.connector("notion", "needs_auth", "needs_auth"))
        press(controller, "notion")
        source.results["finish"] = ConnectAppsResult.Cancelled
        controller.finishSignIn(controller.app("notion"), "http://127.0.0.1/callback?error=access_denied")
        runCurrent()
        assertEquals(ConnectAppState.CANCELLED, controller.app("notion").state)
        assertEquals(ConnectAppsNoticeKind.CANCELLED, controller.state.value.notice?.kind)
    }

    @Test
    fun aModelOnTheComputerNeedsNoQuestion() = runTest {
        val controller = controller(calendar, change = managed())
        source.ai = ai("local")
        press(controller, "google-calendar")
        assertNull(controller.state.value.consentAppId)
        assertEquals(listOf("signIn:m1:google-calendar"), source.calls)
    }

    @Test
    fun aGuidedGoogleAppGoesFromYesToSetupToSignIn() = runTest {
        val controller = controller(calendar)
        press(controller, "google-calendar")
        agree(controller)
        assertEquals("google-calendar", controller.state.value.setupAppId)
        assertTrue("Setup opens before anything is sent", source.calls.isEmpty())
        controller.saveClientAndSignIn(controller.app("google-calendar"), "1.apps.googleusercontent.com", "s")
        runCurrent()
        assertEquals(
            listOf("saveClient:m1:google-calendar:1.apps.googleusercontent.com:s", "consent:m1:google-calendar:openai-plus:true", "signIn:m1:google-calendar"), source.calls,
        )
        assertNull(controller.state.value.setupAppId)
        assertEquals(ConnectAppState.CONNECTING, controller.app("google-calendar").state)
    }

    @Test
    fun aClientTheComputerRefusesIsNotUsed() = runTest {
        val controller = controller(calendar)
        press(controller, "google-calendar")
        agree(controller)
        source.results["saveClient"] = ConnectAppsResult.Refused("locked")
        controller.saveClientAndSignIn(controller.app("google-calendar"), "1.apps.googleusercontent.com", null)
        runCurrent()
        assertFalse(source.calls.any { it.startsWith("signIn") })
        assertEquals("The page stays open", "google-calendar", controller.state.value.setupAppId)
        assertEquals(ConnectAppsNotice(ConnectAppsNoticeKind.NOT_CHANGED, "Google Calendar", "locked"), controller.state.value.notice)
    }

    @Test
    fun appsThatAreNotGooglesGoStraightToTheirSignIn() = runTest {
        val controller = controller(Wire.connector("notion", "needs_auth", "needs_auth"))
        press(controller, "notion")
        assertNull(controller.state.value.consentAppId)
        assertEquals(listOf("signIn:m1:notion"), source.calls)
        assertEquals(ConnectAppState.CONNECTING, controller.app("notion").state)
    }

    @Test
    fun cancellingAndFailingAreSaidAndCanBeTriedAgain() = runTest {
        for ((outcome, state, notice) in listOf(
            Triple(ConnectorOAuthOutcome.CANCELLED, ConnectAppState.CANCELLED, ConnectAppsNoticeKind.CANCELLED),
            Triple(ConnectorOAuthOutcome.ERROR, ConnectAppState.FAILED, ConnectAppsNoticeKind.SIGN_IN_FAILED),
        )) {
            val controller = controller(Wire.connector("notion", "needs_auth", "needs_auth"))
            press(controller, "notion")
            controller.signInReturned(outcome)
            runCurrent()
            assertEquals(state, controller.app("notion").state)
            assertEquals(notice, controller.state.value.notice?.kind)
            source.calls.clear()
            press(controller, "notion")
            assertEquals(listOf("signIn:m1:notion"), source.calls)
        }
    }

    @Test
    fun cancelledIsSaidForAMomentAndThenGone() = runTest {
        val controller = controller(Wire.connector("notion", "needs_auth", "needs_auth"))
        press(controller, "notion")
        controller.signInReturned(ConnectorOAuthOutcome.CANCELLED)
        runCurrent()
        assertEquals(ConnectAppState.CANCELLED, controller.app("notion").state)
        advanceTimeBy(6_000)
        runCurrent()
        assertEquals("The app offers what it offered before", ConnectAppState.NOT_CONNECTED to ConnectAppAction.SIGN_IN, controller.app("notion").let { it.state to it.action })
        assertNull(controller.state.value.notice)
    }

    @Test
    fun anAppIsInstalledAndSignedInInOneGo() = runTest {
        val controller = controller { put("phoneCanInstallCatalog", true) }
        source.onCall = { if (it.startsWith("install")) source.snapshots.getValue("m1").put("connectors", JSONArray().put(Wire.connector(it.substringAfterLast(':'), "needs_auth", "needs_auth"))) }
        press(controller, "notion")
        assertEquals(listOf("install:m1:notion", "signIn:m1:notion"), source.calls)
        source.calls.clear()
        press(controller, "gmail")
        assertTrue("Google asks before it installs", source.calls.isEmpty())
        agree(controller)
        assertEquals(listOf("install:m1:gmail"), source.calls)
        assertEquals("gmail", controller.state.value.setupAppId)
        assertNull(controller.state.value.busyAppId)
    }

    @Test
    fun anAppThatCannotBeInstalledFromHereSendsNothing() = runTest {
        val controller = controller()
        press(controller, "notion")
        assertTrue(source.calls.isEmpty())
        assertEquals("It opens its page with the steps", "notion", controller.state.value.openAppId)
    }

    @Test
    fun aServiceThatRegistersNobodyAsksForAClient() = runTest {
        val controller = controller(Wire.connector("linear", "needs_auth", "needs_auth"))
        source.results["signIn"] = ConnectAppsResult.NeedsClient
        press(controller, "linear")
        assertEquals("linear", controller.state.value.setupAppId)
        assertEquals("That is no failure of the app", ConnectAppState.NOT_CONNECTED, controller.app("linear").state)
    }

    @Test
    fun aLateAnswerOfTheLastComputerIsDropped() = runTest {
        val gate = CompletableDeferred<Unit>()
        source.snapshots["m1"] = Wire.snapshot(Wire.connector("notion", "connected"))
        source.waits["m1"] = gate
        val controller = ConnectAppsController(source, backgroundScope)
        controller.machinesChanged(machines, "m1")
        controller.refresh()
        runCurrent()
        controller.selectMachine("m2")
        controller.refresh()
        runCurrent()
        gate.complete(Unit)
        runCurrent()
        assertEquals("m2", controller.state.value.machineId)
        assertEquals(ConnectAppsPhase.READY, controller.state.value.phase)
        assertEquals(0, controller.state.value.view.connectedCount)
        press(controller, "notion")
        controller.machinesChanged(machines, "m1")
        assertEquals("The person's choice stays", "m2", controller.state.value.machineId)
        controller.machinesChanged(machines, "m2")
        controller.machinesChanged(machines, "m1")
        assertEquals("Until the page behind goes to another computer", "m1", controller.state.value.machineId)
    }

    @Test
    fun aCallThatEndsAfterTheComputerChangedTouchesNothingThere() = runTest {
        for (slow in listOf("saveClient", "install", "consent", "finish", "signIn")) {
            source.calls.clear()
            source.callWaits.clear()
            source.browsers = 0
            val gate = CompletableDeferred<Unit>().also { source.callWaits[slow] = it }
            val both = listOf("google-calendar", "notion").map { Wire.connector(it, "needs_auth", "needs_auth") }
            val here: JSONObject.() -> Unit = {
                managed()(this)
                put("phoneCanInstallCatalog", true).put("googleAiTransfer", ruling("commercial_or_api_confirm"))
            }
            val controller = controller(*both.toTypedArray(), change = here)
            // Nothing is asked about on the other computer, which must not count for this one.
            source.snapshots["m2"] = Wire.snapshot(*both.toTypedArray(), Wire.connector("linear", "needs_auth", "needs_auth")) {
                here()
                put("googleAiTransfer", ruling("local_only"))
            }
            when (slow) {
                "saveClient" -> controller.saveClientAndSignIn(controller.app("google-calendar"), "id", null)
                "install" -> press(controller, "linear")
                "finish" -> controller.finishSignIn(controller.app("notion"), "http://127.0.0.1/callback")
                "signIn" -> press(controller, "notion")
                else -> {
                    press(controller, "google-calendar")
                    agree(controller)
                }
            }
            runCurrent()
            controller.selectMachine("m2")
            controller.refresh()
            runCurrent()
            gate.complete(Unit)
            runCurrent()
            val state = controller.state.value
            assertEquals("$slow opened a browser: " + source.calls, 0, source.browsers)
            if (slow != "signIn") assertFalse("$slow went on to a sign-in: " + source.calls, source.calls.any { it.startsWith("signIn") })
            assertEquals("$slow left a trace on the other computer", listOf(null, null, null, null), listOf(state.consentAppId, state.setupAppId, state.notice, state.busyAppId))
            assertEquals(slow, List(3) { ConnectAppState.NOT_CONNECTED }, listOf("google-calendar", "notion", "linear").map { controller.app(it).state })
        }
    }

    @Test
    fun aLocalModelIsRememberedSoThatAnotherAiAsks() = runTest {
        val controller = controller(calendar, change = managed())
        source.ai = ai("local")
        press(controller, "google-calendar")
        source.snapshots["m1"] = Wire.snapshot(Wire.connector("google-calendar", "connected"), change = managed())
        controller.signInReturned(ConnectorOAuthOutcome.OK)
        runCurrent()
        assertFalse(controller.app("google-calendar").reconfirm)
        source.ai = AiRecipient()
        controller.refresh()
        runCurrent()
        assertTrue(controller.app("google-calendar").reconfirm)
    }

    @Test
    fun turningASignedInAppBackOnRecordsTheYesFirst() = runTest {
        val controller = controller(Wire.connector("google-calendar", "connected") { put("enabled", false).put("accounts", JSONArray().put(Wire.account("default", "default"))) }) {
            managed()(this)
            put("googleAiTransfer", ruling("commercial_or_api_confirm"))
        }
        source.onCall = { if (it.startsWith("enabled")) source.snapshots.getValue("m1").getJSONArray("connectors").getJSONObject(0).put("enabled", true) }
        press(controller, "google-calendar")
        assertTrue(source.calls.isEmpty())
        agree(controller)
        assertEquals(listOf("consent:m1:google-calendar:fp-1:true", "enabled:m1:google-calendar:true"), source.calls)
        assertEquals("fp-1", source.agreed["m1/google-calendar"])
        source.snapshots.getValue("m1").getJSONArray("connectors").getJSONObject(0).put("enabled", false)
        controller.refresh()
        runCurrent()
        source.calls.clear()
        source.results["consent"] = ConnectAppsResult.Blocked(AiBlockReason.UNKNOWN)
        press(controller, "google-calendar")
        agree(controller)
        assertFalse("A no keeps it off", source.calls.any { it.startsWith("enabled") })
    }

    @Test
    fun theAccountThatIsSignedOutIsTheOneThatSignsIn() = runTest {
        val accounts = JSONArray().put(Wire.account("work", "Work")).put(Wire.account("home", "Home", needsSignIn = true, isDefault = false))
        press(controller(Wire.connector("notion", "connected") { put("accounts", accounts) }), "notion")
        press(controller(Wire.connector("notion", "needs_auth") { put("accounts", JSONArray().put(Wire.account("default", "default", needsSignIn = true))) }), "notion")
        press(controller(Wire.connector("notion", "needs_auth")), "notion")
        press(controller(Wire.connector("notion", "expired") { put("accounts", JSONArray().put(Wire.account("work", "Work"))) }), "notion")
        assertEquals(listOf("home", null, null, "work"), source.accounts)
    }

    @Test
    fun anAiThatChangesRightAfterTheYesGetsNoYes() = runTest {
        val off = Wire.connector("google-calendar", "connected") { put("enabled", false) }
        val on = Wire.connector("google-calendar", "connected")
        for ((case, connector) in listOf("sign in" to calendar, "turn on" to off, "confirm again" to on)) {
            source.calls.clear()
            source.agreed.clear()
            if (case == "confirm again") source.agreed["m1/google-calendar"] = "older"
            source.ai = AiRecipient()
            val controller = controller(connector, change = managed())
            press(controller, "google-calendar")
            controller.agree()
            source.ai = ai("claude-max")
            runCurrent()
            assertTrue("$case: " + source.calls, source.calls.isEmpty())
            assertFalse(case, source.agreed["m1/google-calendar"] == "claude-max")
            assertEquals("$case asks about the new one", "Claude", controller.state.value.consentRecipient?.aiName)
        }
    }

    @Test
    fun aSignOutTheComputerRefusesChangesNothing() = runTest {
        val controller = controller(Wire.connector("google-calendar", "connected") { put("accounts", JSONArray().put(Wire.account("default", "default"))) }) {
            managed()(this)
            put("googleAiTransfer", ruling("commercial_or_api_confirm"))
        }
        source.agreed["m1/google-calendar"] = "fp-1"
        source.results["signOut"] = ConnectAppsResult.Refused("no")
        controller.disconnect(controller.app("google-calendar"))
        runCurrent()
        assertEquals(listOf("signOut:m1:google-calendar"), source.calls)
        assertEquals("fp-1", source.agreed["m1/google-calendar"])
    }

    @Test
    fun aNewClientWithoutASecretTakesTheOldSecretAway() = runTest {
        val controller = controller(Wire.connector("notion", "needs_auth")) { put("ownClientIds", JSONArray().put("notion")) }
        controller.saveClientAndSignIn(controller.app("notion"), "new", "")
        runCurrent()
        assertEquals("saveClient:m1:notion:new: ", source.calls.first())
    }

    @Test
    fun eachWayAComputerCanFailIsItsOwnPhase() = runTest {
        for ((load, phase) in listOf(
            ConnectAppsLoad.Offline to ConnectAppsPhase.OFFLINE, ConnectAppsLoad.Relayed to ConnectAppsPhase.RELAYED, ConnectAppsLoad.Failed("no") to ConnectAppsPhase.FAILED,
        )) {
            source.loads["m1"] = load
            assertEquals(phase, controller().state.value.phase)
        }
        val none = ConnectAppsController(source, backgroundScope)
        none.machinesChanged(emptyList(), null)
        assertEquals(ConnectAppsPhase.NO_COMPUTER, none.state.value.phase)
    }

    @Test
    fun aComputerThatComesBackIsAskedAgain() = runTest {
        source.loads["m1"] = ConnectAppsLoad.Offline
        val controller = ConnectAppsController(source, backgroundScope)
        val off = machines.map { it.copy(status = FleetStatus.OFFLINE) }
        controller.machinesChanged(off, "m1")
        controller.refresh()
        runCurrent()
        assertEquals(ConnectAppsPhase.OFFLINE, controller.state.value.phase)
        source.loads.clear()
        controller.machinesChanged(machines, "m1")
        runCurrent()
        assertEquals(ConnectAppsPhase.READY, controller.state.value.phase)
    }

    @Test
    fun aSignInFinishedOnTheComputerShowsWhenTheAppIsInFrontAgain() = runTest {
        val controller = controller(Wire.connector("notion", "needs_auth", "needs_auth"))
        press(controller, "notion")
        controller.resumed()
        runCurrent()
        assertEquals("Still open in the browser", ConnectAppState.CONNECTING, controller.app("notion").state)
        source.snapshots["m1"] = Wire.snapshot(Wire.connector("notion", "connected"))
        controller.resumed()
        runCurrent()
        assertEquals(ConnectAppState.CONNECTED, controller.app("notion").state)
    }

    @Test
    fun theSecondAccountSignsInWhileTheAppStaysConnected() = runTest {
        fun notion(isSignedOut: Boolean) = Wire.connector("notion", "connected") {
            put("accounts", JSONArray().put(Wire.account("work", "Work")).put(Wire.account("side", "Side", needsSignIn = isSignedOut, isDefault = false)))
        }
        val controller = controller(notion(isSignedOut = true))
        press(controller, "notion")
        assertEquals("The sign-in is for the account that is signed out", listOf<String?>("side"), source.accounts)
        controller.resumed()
        runCurrent()
        assertEquals("Connected all along, so that alone does not end the sign-in", ConnectAppState.CONNECTING, controller.app("notion").state)
        source.snapshots["m1"] = Wire.snapshot(notion(isSignedOut = false))
        controller.resumed()
        runCurrent()
        assertEquals(ConnectAppState.CONNECTED to ConnectAppAction.MANAGE, controller.app("notion").let { it.state to it.action })
    }

    @Test
    fun aSignInEndsWhenItsAccountIsBackAlthoughAnotherOneIsNot() = runTest {
        fun notion(vararg signedOut: Boolean) = Wire.connector("notion", "connected") {
            put("accounts", JSONArray(signedOut.mapIndexed { index, out -> Wire.account("a$index", "Account $index", needsSignIn = out, isDefault = index == 0) }))
        }
        val controller = controller(notion(false, true, true))
        press(controller, "notion")
        source.snapshots["m1"] = Wire.snapshot(notion(false, false, true))
        controller.resumed()
        runCurrent()
        assertEquals("The next account can sign in", ConnectAppState.CONNECTED to ConnectAppAction.SIGN_IN_AGAIN, controller.app("notion").let { it.state to it.action })
        press(controller, "notion")
        assertEquals(listOf<String?>("a1", "a2"), source.accounts)
    }

    @Test
    fun approvalAndChangedAbilitiesAreDecidedWithWhatWasShown() = runTest {
        val controller = controller(Wire.connector("figma", "needs_reconsent", "needs_reconsent")) {
            put("pendingApprovals", JSONArray().put(JSONObject().put("kind", "install_preview").put("approvalId", "a1").put("approvalHash", "h1").put("connectorId", "notion")))
        }
        controller.reconsent(controller.app("figma"))
        runCurrent()
        controller.decide(controller.app("notion"), approve = false)
        runCurrent()
        assertEquals(listOf("reconsent:m1:figma:sha-figma", "decide:m1:a1:false"), source.calls)
    }

    @Test
    fun theDotIsReadAtMostOnceInAWhile() = runTest {
        var now = 1_000L
        var loads = 0
        val counting = object : ConnectAppsSource by source {
            override suspend fun load(machineId: String): ConnectAppsLoad {
                loads++
                return source.load(machineId)
            }
        }
        val controller = ConnectAppsController(counting, backgroundScope, nowMs = { now })
        controller.machinesChanged(machines, "m1")
        repeat(3) {
            controller.refreshIfOld()
            runCurrent()
        }
        assertEquals(1, loads)
        now += 10 * 60_000L
        controller.refreshIfOld()
        runCurrent()
        assertEquals(2, loads)
    }
}
