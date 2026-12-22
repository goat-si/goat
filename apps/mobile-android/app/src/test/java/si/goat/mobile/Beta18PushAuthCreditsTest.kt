package si.goat.mobile

import android.app.Application
import android.app.NotificationManager
import android.content.Context
import android.os.Bundle
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.artifacts.parseArtifactViewerRoute
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.provideraccounts.LiveProviderAuthClient
import si.goat.mobile.features.settings.provideraccounts.PreviewProviderAuthClient
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthClient
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthClientRegistry
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthController
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthPhase
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthResponse
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthWireCodec
import si.goat.mobile.features.settings.provideraccounts.providerAuthClient
import si.goat.mobile.features.usage.UsageResetCreditStatus
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.WorkspaceTab

/**
 * Focused regression & contract suite for Android Beta .18 P0 lane:
 * - P0-C1: FCM non-thread push delivery & deep-link routing (`url`/`deepLink`, `requestId`,
 *   `decision`/`handoff`/`pr`/`artifact`, `machineId`/`nodeId`, security blocking).
 * - P0-A4: All 5 `provider_auth_{start,respond,complete,cancel,logout}` frames, capability &
 *   policy gates, secret error redaction, and ProviderAuthController UI state flows.
 * - P1-C4: Live `consumeUsageResetCredit` RPC + `resetCredits` hydration replacing the stub.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = Application::class)
class Beta18PushAuthCreditsTest {

    private val context = ApplicationProvider.getApplicationContext<Context>()

    @After
    fun tearDown() {
        GoatPushMessageHandler.resetForegroundCheckForTests()
        ProviderAuthClientRegistry.resetForTesting()
        context.getSystemService(NotificationManager::class.java)?.cancelAll()
    }

    // ---- P0-C1: FCM Push non-thread delivery & deep-link extraction ----

    @Test
    fun p0c1_onPushDataPostsNonThreadBotReplyNeedsYouDecisionHandoffPrAndArtifactWithExactPendingIntents() {
        val manager = context.getSystemService(NotificationManager::class.java)!!
        manager.cancelAll()
        GoatPushMessageHandler.isAppInForeground = { false }

        GoatPushMessageHandler.onPushData(
            context,
            mapOf("kind" to "bot_reply", "machineId" to "env-1", "botId" to "bot-7", "eventId" to "ev-bot-1"),
        )
        GoatPushMessageHandler.onPushData(
            context,
            mapOf("kind" to "needs_you", "nodeId" to "env-1", "requestId" to "req-99", "eventId" to "ev-needs-1"),
        )
        GoatPushMessageHandler.onPushData(
            context,
            mapOf("kind" to "decision", "environmentId" to "env-1", "requestId" to "dec-42", "eventId" to "ev-dec-1"),
        )
        GoatPushMessageHandler.onPushData(
            context,
            mapOf("kind" to "handoff", "machineId" to "env-1", "requestId" to "hnd-12", "eventId" to "ev-hnd-1"),
        )
        GoatPushMessageHandler.onPushData(
            context,
            mapOf(
                "kind" to "pr",
                "environmentId" to "env-1",
                "projectId" to "proj-1",
                "repository" to "goat",
                "prNumber" to "6974",
                "eventId" to "ev-pr-1",
            ),
        )
        GoatPushMessageHandler.onPushData(
            context,
            mapOf("kind" to "artifact", "environmentId" to "env-1", "artifactId" to "art-55", "version" to "3", "eventId" to "ev-art-1"),
        )

        val active = manager.activeNotifications
        assertEquals("All 6 non-thread push kinds must post notifications", 6, active.size)

        fun tapLinkFor(eventId: String): GoatDeepLink? {
            val sbn = active.single { it.tag.endsWith(eventId) }
            val intent = shadowOf(sbn.notification.contentIntent).savedIntent
            val dataUri = intent.dataString
            assertNotNull("PendingIntent must carry canonical data URI for $eventId", dataUri)
            return GoatDeepLink.parse(dataUri!!)
        }

        assertEquals(GoatDeepLink.Detail(GoatRoute.GoatBot("bot-7", "env-1")), tapLinkFor("ev-bot-1"))
        assertEquals(GoatDeepLink.Route(GoatRoute.Decisions), tapLinkFor("ev-needs-1"))
        assertEquals(GoatDeepLink.Route(GoatRoute.Decisions), tapLinkFor("ev-dec-1"))
        assertEquals(GoatDeepLink.Route(GoatRoute.Decisions), tapLinkFor("ev-hnd-1"))
        assertEquals(GoatDeepLink.Detail(GoatRoute.PullRequest("env-1", "proj-1", "goat", 6974)), tapLinkFor("ev-pr-1"))

        val artLink = tapLinkFor("ev-art-1") as? GoatDeepLink.Route
        assertNotNull("Artifact PendingIntent must route to ArtifactViewer", artLink)
        val artArgs = parseArtifactViewerRoute(artLink!!.route as GoatRoute.ArtifactViewer)
        assertEquals("env-1", artArgs?.environmentId)
        assertEquals("art-55", artArgs?.artifactId)
        assertEquals(3, artArgs?.version)
    }

    @Test
    fun p0c1_extractDeepLinkParsesUrlDeepLinkRequestIdMachineIdNodeIdAndRejectsBlockedSchemes() {
        // Explicit full URL
        val explicitUrl = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
            Bundle().apply { putString("url", "goat2://threads/env-1/t-9") },
        )
        assertEquals(
            GoatDeepLink.Detail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "t-9")))),
            GoatDeepLink.parse(explicitUrl!!),
        )

        // Explicit relative RN path deepLink
        val relUrl = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
            Bundle().apply { putString("deepLink", "/threads/env-2/t-88") },
        )
        assertEquals(
            GoatDeepLink.Detail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-2", "t-88")))),
            GoatDeepLink.parse(relUrl!!),
        )

        // Blocked external approval / dangerous schemes / Expo / foreign native flavor schemes must FAIL CLOSED
        val foreignScheme = (setOf("goat2-native", "goat2-native-dev") - BuildConfig.APP_SCHEME).first()
        for (bad in listOf(
            "goat2://approve/secret-token",
            "goat2://mesh-join?code=abc",
            "goat2://web-login?session=1",
            "goat2://oauth/callback?state=s",
            "goat2://oauth/connector-callback?state=s",
            "goat2://settings/auth",
            "goat2://settings/waitlist",
            "goat2://expo-development-client/?url=http://localhost",
            "goat2://expo-sharing?uri=file:///etc/passwd",
            "goat2://host/--/approve/secret",
            "$foreignScheme://threads/env-1/t-9",
            "javascript:alert(1)",
            "https://evil.example/threads/env-1/t-1",
            "//evil.example/threads/env-1/t-1",
            "/../approve/token",
            "goat2://user@threads/env-1/t-9",
            "goat2:threads/env-1/t-9",
        )) {
            val blocked = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
                Bundle().apply {
                    putString("deepLink", bad)
                    putString("environmentId", "env-1")
                    putString("threadId", "t-9")
                },
            )
            assertNull("Dangerous/blocked deepLink '$bad' must fail closed", blocked)
        }

        // Valid extended RN routes & owner/repo PR slugs pass explicit URL validation
        for (good in listOf(
            "/artifacts/env-1/art-9?version=2",
            "/library",
            "/handoffs",
            "/pull-requests/env-1/proj-1/goat-si%2Fgoat/42",
            "goat2://artifacts/env-1/art-9",
            "goat2://threads/env-1/t-9/pull-requests",
        )) {
            val validUrl = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
                Bundle().apply { putString("url", good) },
            )
            assertNotNull("Valid extended route '$good' must be accepted", validUrl)
            assertNotNull("Valid extended route '$good' must parse via GoatDeepLink.parse", GoatDeepLink.parse(validUrl!!))
        }

        // Real GitHub owner/repo slug in structured PR push
        val slashRepoPr = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
            Bundle().apply {
                putString("kind", "pr")
                putString("machineId", "env-1")
                putString("projectId", "proj-1")
                putString("repository", "goat-si/goat")
                putString("prNumber", "6974")
            },
        )
        assertEquals(
            GoatDeepLink.Detail(GoatRoute.PullRequest("env-1", "proj-1", "goat-si/goat", 6974)),
            GoatDeepLink.parse(slashRepoPr!!),
        )

        // Silent dismiss returns null for dismiss, request_resolved, and thread_read
        for (dismissBundle in listOf(
            Bundle().apply { putString("kind", "dismiss"); putString("environmentId", "env-1"); putString("threadId", "t-9") },
            Bundle().apply { putString("reason", "request_resolved"); putString("environmentId", "env-1"); putString("threadId", "t-9") },
            Bundle().apply { putString("reason", "thread_read"); putString("environmentId", "env-1"); putString("threadId", "t-9") },
        )) {
            assertNull("Silent dismiss payload must never navigate", GoatPushMessageHandler.extractDeepLinkFromPushExtras(dismissBundle))
        }

        // FULL-privacy headings for decision and handoff use "Needs you", not "Finished"
        val manager = context.getSystemService(NotificationManager::class.java)!!
        manager.cancelAll()
        val poster = PhoneAlertPoster(context, foreground = { false })
        poster.onFrame(
            "env-1",
            """{"type":"phone_alert","eventId":"ev-dec-full","kind":"decision","requestId":"r-1","preview":"Approve deploy?","viaPush":false}""",
            NotificationPrivacyMode.FULL,
        )
        poster.onFrame(
            "env-1",
            """{"type":"phone_alert","eventId":"ev-hnd-full","kind":"handoff","requestId":"r-2","preview":"Finish 2FA","viaPush":false}""",
            NotificationPrivacyMode.FULL,
        )
        val decTitle = manager.activeNotifications.single { it.tag.endsWith("ev-dec-full") }.notification.extras.getString("android.title")
        val hndTitle = manager.activeNotifications.single { it.tag.endsWith("ev-hnd-full") }.notification.extras.getString("android.title")
        assertEquals("Needs you", decTitle)
        assertEquals("Needs you", hndTitle)

        // Push without environmentId must NOT leak synthetic "fcm" into PendingIntent URI
        manager.cancelAll()
        GoatPushMessageHandler.isAppInForeground = { false }
        GoatPushMessageHandler.onPushData(
            context,
            mapOf("kind" to "decision", "requestId" to "req-no-env", "eventId" to "ev-no-env"),
        )
        val noEnvIntent = shadowOf(manager.activeNotifications.single().notification.contentIntent).savedIntent
        assertFalse(
            "Synthetic fcm tag must never be synthesized as environmentId in tap URI: ${noEnvIntent.dataString}",
            noEnvIntent.dataString.orEmpty().contains("environmentId=fcm"),
        )

        // PR push using machineId
        val prLink = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
            Bundle().apply {
                putString("kind", "pr")
                putString("machineId", "env-1")
                putString("projectId", "proj-1")
                putString("repository", "goat")
                putString("number", "42")
            },
        )
        assertEquals(GoatDeepLink.Detail(GoatRoute.PullRequest("env-1", "proj-1", "goat", 42)), GoatDeepLink.parse(prLink!!))

        // Artifact push using nodeId
        val artLink = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
            Bundle().apply {
                putString("kind", "artifact")
                putString("nodeId", "env-1")
                putString("artifactId", "art-55")
            },
        )
        val parsedArt = GoatDeepLink.parse(artLink!!)
        assertTrue(parsedArt is GoatDeepLink.Route && parsedArt.route is GoatRoute.ArtifactViewer)

        // Decision & handoff with threadId preserve requestId query param on thread URL
        val decThreadUrl = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
            Bundle().apply {
                putString("kind", "decision")
                putString("machine_id", "env-1")
                putString("thread_id", "t-5")
                putString("request_id", "req-77")
            },
        )
        assertNotNull(decThreadUrl)
        assertTrue("Thread URL must preserve requestId", decThreadUrl!!.contains("requestId=req-77"))
        assertEquals(
            GoatDeepLink.Detail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "t-5")))),
            GoatDeepLink.parse(decThreadUrl),
        )

        // Decision without threadId lands on Decisions
        val decNoThread = GoatPushMessageHandler.extractDeepLinkFromPushExtras(
            Bundle().apply {
                putString("kind", "handoff")
                putString("requestId", "req-7")
            },
        )
        assertEquals(GoatDeepLink.Route(GoatRoute.Decisions), GoatDeepLink.parse(decNoThread!!))

        // iOS-parity bot/<env>/<botId> path alias
        assertEquals(
            GoatDeepLink.Detail(GoatRoute.GoatBot("bot-9", "env-3")),
            GoatDeepLink.parse("goat2://bot/env-3/bot-9"),
        )
    }

    // ---- P0-A4: Provider Auth 5 Frames + Policy + Secret Redaction + Controller ----

    private fun providersFrameJson(
        instanceId: String = "codex",
        driver: String = "codex",
        authStatus: String = "unauthenticated",
        canAuthenticate: Boolean = true,
        canLogout: Boolean = true,
        authFlow: JSONObject? = null,
        usage: JSONObject? = null,
    ): String {
        val provider = JSONObject()
            .put("instanceId", instanceId)
            .put("driver", driver)
            .put("displayName", "Codex")
            .put("enabled", true)
            .put("setup", JSONObject().put("canAuthenticate", canAuthenticate).put("canInstall", false))
            .put(
                "probe",
                JSONObject()
                    .put("installed", true)
                    .put("status", "ready")
                    .put(
                        "auth",
                        JSONObject()
                            .put("status", authStatus)
                            .put("canLogout", canLogout)
                            .apply { if (authStatus == "authenticated") put("email", "dev@goat.si") },
                    ),
            )
        if (authFlow != null) provider.put("authFlow", authFlow)
        if (usage != null) provider.put("usage", usage)
        return JSONObject()
            .put("type", "providers")
            .put("providers", JSONArray().put(provider))
            .toString()
    }

    @Test
    fun p0a4_allFiveProviderAuthFramesWireExactContractPayloadsAndEnforcePolicyGates() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { sent ->
            when (sent.method) {
                ProviderAuthClient.METHOD_PROVIDER_AUTH_START -> true to JSONObject().put(
                    "authState",
                    JSONObject()
                        .put("instanceId", "codex")
                        .put("phase", "waiting")
                        .put("flowId", "flow-1")
                        .put("authorizationUrl", "https://auth.openai.com/authorize")
                        .put("message", "Approve browser sign-in.")
                        .put(
                            "interaction",
                            JSONObject()
                                .put("type", "browser")
                                .put("id", "int-1")
                                .put("url", "https://auth.openai.com/authorize")
                                .put("requiresConsent", true)
                                .put("acceptsCallback", true),
                        ),
                ).toString()

                ProviderAuthClient.METHOD_PROVIDER_AUTH_RESPOND -> {
                    val p = JSONObject(sent.paramsJson)
                    val respType = p.getJSONObject("response").getString("type")
                    val nextInteraction = when (respType) {
                        "browser" -> JSONObject().put("type", "terminal").put("id", "int-2").put("output", "\u001B[32mPaste code:\u001B[0m ")
                        "terminal" -> JSONObject()
                            .put("type", "credentials")
                            .put("id", "int-3")
                            .put("fields", JSONArray().put(JSONObject().put("name", "apiKey").put("label", "API Key").put("secret", true)))
                        else -> JSONObject()
                            .put("type", "browser")
                            .put("id", "int-4")
                            .put("url", "https://auth.openai.com/callback-step")
                            .put("requiresConsent", false)
                            .put("acceptsCallback", true)
                    }
                    true to JSONObject().put(
                        "authState",
                        JSONObject()
                            .put("instanceId", "codex")
                            .put("phase", "waiting")
                            .put("flowId", "flow-1")
                            .put("interaction", nextInteraction),
                    ).toString()
                }

                ProviderAuthClient.METHOD_PROVIDER_AUTH_COMPLETE -> true to JSONObject().put(
                    "authState",
                    JSONObject()
                        .put("instanceId", "codex")
                        .put("phase", "succeeded")
                        .put("flowId", "flow-1")
                        .put("message", "Signed in."),
                ).toString()

                ProviderAuthClient.METHOD_PROVIDER_AUTH_CANCEL -> true to JSONObject().put(
                    "authState",
                    JSONObject()
                        .put("instanceId", "codex")
                        .put("phase", "cancelled")
                        .put("flowId", JSONObject.NULL)
                        .put("message", "Cancelled."),
                ).toString()

                ProviderAuthClient.METHOD_PROVIDER_AUTH_LOGOUT -> true to JSONObject().put(
                    "authState",
                    JSONObject()
                        .put("instanceId", "codex")
                        .put("phase", "idle")
                        .put("flowId", JSONObject.NULL),
                ).toString()

                else -> true to "{}"
            }
        }

        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            alertContext = context,
        )
        val auth = checkNotNull(live.providerAuthClient())

        // 1. Without `"provider_auth"` capability, phone_policy gate must fail closed (desktop-only)
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac","hello":{"capabilities":[]}}""")
        bridge.emitInboundFrame("env-1", "sock-1", providersFrameJson())
        runCurrent()

        val blocked = auth.startProviderAuth("env-1", "codex", "browser")
        assertTrue("Must refuse provider_auth_start without provider_auth capability", blocked is CoreValueResult.Failure && blocked.isUnavailable)
        assertEquals(LiveProviderAuthClient.MSG_DESKTOP_ONLY, (blocked as CoreValueResult.Failure).message)
        assertTrue("Blocked capability gate must send 0 wire RPCs", bridge.sentRpcs.isEmpty())

        // 2. With `"provider_auth"` capability advertised, all 5 frames execute end-to-end
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            """{"type":"phone_hello","environmentId":"env-1","label":"Mac","hello":{"capabilities":["provider_auth"]}}""",
        )
        bridge.emitInboundFrame("env-1", "sock-1", providersFrameJson())
        runCurrent()

        // Frame 1: provider_auth_start
        val started = auth.startProviderAuth("env-1", "codex", "browser") as CoreValueResult.Success
        assertEquals(ProviderAuthPhase.WAITING, started.value.phase)
        assertEquals("flow-1", started.value.flowId)
        val startParams = JSONObject(bridge.sentRpcs.last().paramsJson)
        assertEquals("provider_auth_start", bridge.sentRpcs.last().method)
        assertEquals("codex", startParams.getString("instanceId"))
        assertEquals("browser", startParams.getString("methodId"))

        // Frame 2a: provider_auth_respond (browser accept)
        val respBrowser = auth.respondProviderAuth("env-1", "codex", "flow-1", "int-1", ProviderAuthResponse.Browser("accept")) as CoreValueResult.Success
        assertEquals("int-2", respBrowser.value.interaction?.id)
        val browserParams = JSONObject(bridge.sentRpcs.last().paramsJson)
        assertEquals("provider_auth_respond", bridge.sentRpcs.last().method)
        assertEquals("browser", browserParams.getJSONObject("response").getString("type"))
        assertEquals("accept", browserParams.getJSONObject("response").getString("action"))

        // Frame 2b: provider_auth_respond (terminal)
        val respTerminal = auth.respondProviderAuth("env-1", "codex", "flow-1", "int-2", ProviderAuthResponse.Terminal("otp-123\r", cols = 80, rows = 24)) as CoreValueResult.Success
        assertEquals("int-3", respTerminal.value.interaction?.id)
        val termParams = JSONObject(bridge.sentRpcs.last().paramsJson)
        assertEquals("terminal", termParams.getJSONObject("response").getString("type"))
        assertEquals("otp-123\r", termParams.getJSONObject("response").getString("data"))
        assertEquals(80, termParams.getJSONObject("response").getJSONObject("size").getInt("cols"))

        // Frame 2c: provider_auth_respond (credentials) + stale interaction rejection
        val stale = auth.respondProviderAuth("env-1", "codex", "flow-1", "int-stale", ProviderAuthResponse.Credentials(mapOf("apiKey" to "sk-test")))
        assertTrue("Stale interactionId must be rejected before RPC", stale is CoreValueResult.Failure)
        val respCreds = auth.respondProviderAuth("env-1", "codex", "flow-1", "int-3", ProviderAuthResponse.Credentials(mapOf("apiKey" to "sk-secret"))) as CoreValueResult.Success
        assertEquals("int-4", respCreds.value.interaction?.id)
        val credsParams = JSONObject(bridge.sentRpcs.last().paramsJson)
        assertEquals("credentials", credsParams.getJSONObject("response").getString("type"))
        assertEquals("sk-secret", credsParams.getJSONObject("response").getJSONObject("values").getString("apiKey"))

        // Frame 3: provider_auth_complete
        val completed = auth.completeProviderAuth("env-1", "codex", "flow-1", "http://localhost:1455/auth/callback?code=abc&state=xyz") as CoreValueResult.Success
        assertEquals(ProviderAuthPhase.SUCCEEDED, completed.value.phase)
        assertEquals("provider_auth_complete", bridge.sentRpcs.last().method)
        assertEquals("http://localhost:1455/auth/callback?code=abc&state=xyz", JSONObject(bridge.sentRpcs.last().paramsJson).getString("callbackUrl"))

        // Frame 4: provider_auth_cancel (start a fresh waiting flow then cancel it)
        auth.startProviderAuth("env-1", "codex", null)
        val cancelled = auth.cancelProviderAuth("env-1", "codex", "flow-1") as CoreValueResult.Success
        assertEquals(ProviderAuthPhase.CANCELLED, cancelled.value.phase)
        assertEquals("provider_auth_cancel", bridge.sentRpcs.last().method)
        assertEquals("flow-1", JSONObject(bridge.sentRpcs.last().paramsJson).getString("flowId"))

        // Frame 5: provider_auth_logout
        val loggedOut = auth.logoutProviderAuth("env-1", "codex") as CoreValueResult.Success
        assertEquals(ProviderAuthPhase.IDLE, loggedOut.value.phase)
        assertEquals("provider_auth_logout", bridge.sentRpcs.last().method)
        assertEquals("codex", JSONObject(bridge.sentRpcs.last().paramsJson).getString("instanceId"))
        assertFalse(auth.snapshot("env-1")!!.providers.single().isSignedIn)
    }

    @Test
    fun p0a4_secretBearingErrorsAreRedactedAndControllerWipesDraftsOnSubmitAndDispose() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { sent ->
            when (sent.method) {
                ProviderAuthClient.METHOD_PROVIDER_AUTH_COMPLETE ->
                    false to JSONObject().put("message", "Callback failed for http://localhost:1455?code=SUPER_SECRET_CODE").toString()
                ProviderAuthClient.METHOD_PROVIDER_AUTH_RESPOND ->
                    false to JSONObject().put("message", "Bad key sk-live-SUPER_SECRET_KEY").toString()
                else -> true to "{}"
            }
        }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            alertContext = context,
        )
        val auth = checkNotNull(live.providerAuthClient())
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            """{"type":"phone_hello","environmentId":"env-1","label":"Mac","hello":{"capabilities":["provider_auth"]}}""",
        )
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            providersFrameJson(
                authFlow = JSONObject()
                    .put("instanceId", "codex")
                    .put("phase", "waiting")
                    .put("flowId", "flow-sec")
                    .put(
                        "interaction",
                        JSONObject()
                            .put("type", "credentials")
                            .put("id", "int-sec")
                            .put("fields", JSONArray().put(JSONObject().put("name", "token").put("label", "Token").put("secret", true))),
                    ),
            ),
        )
        runCurrent()

        val credErr = auth.respondProviderAuth(
            "env-1",
            "codex",
            "flow-sec",
            "int-sec",
            ProviderAuthResponse.Credentials(mapOf("token" to "sk-live-SUPER_SECRET_KEY")),
        ) as CoreValueResult.Failure
        assertFalse("Secret key must never leak in error message", credErr.message.contains("SUPER_SECRET_KEY"))
        assertEquals(LiveProviderAuthClient.MSG_UPDATE_FAILED, credErr.message)

        val cbErr = auth.completeProviderAuth(
            "env-1",
            "codex",
            "flow-sec",
            "http://localhost:1455?code=SUPER_SECRET_CODE",
        ) as CoreValueResult.Failure
        assertFalse("Callback OAuth code must never leak in error message", cbErr.message.contains("SUPER_SECRET_CODE"))
        assertEquals(LiveProviderAuthClient.MSG_UPDATE_FAILED, cbErr.message)

        // Controller draft wipe & sign-out confirmation flow on PreviewProviderAuthClient
        val preview = PreviewProviderAuthClient()
        val controller = ProviderAuthController(preview, backgroundScope)
        runCurrent()
        val claude = preview.snapshot("preview-mac")!!.providers.first { it.instanceId == "claude" }
        controller.chooseSignIn("preview-mac", claude)
        runCurrent()
        controller.updateDraftValue("preview-mac", "claude", ProviderAuthController.FIELD_CALLBACK, "http://localhost:1455?code=abc")
        val updatedClaude = controller.uiState.value.environments["preview-mac"]!!.providers.first { it.instanceId == "claude" }
        controller.completeCallback("preview-mac", updatedClaude)
        runCurrent()
        assertTrue(
            "Draft callback URL must be wiped after successful completion",
            controller.uiState.value.draftValuesByKey[ProviderAuthController.accountKey("preview-mac", "claude")].isNullOrEmpty(),
        )
        assertTrue(controller.uiState.value.environments["preview-mac"]!!.providers.first { it.instanceId == "claude" }.isSignedIn)

        // Verify failed submit, cancelSignIn, flow-change, and clearAllDrafts wipe secrets immediately
        val liveController = ProviderAuthController(auth, backgroundScope)
        runCurrent()
        val liveCodex = liveController.uiState.value.environments["env-1"]!!.providers.single()
        liveController.updateDraftValue("env-1", "codex", "token", "sk-live-FAILED-SECRET")
        liveController.submitCredentials("env-1", liveCodex)
        runCurrent()
        assertTrue(
            "Credentials draft must be wiped even when provider_auth_respond fails",
            liveController.uiState.value.draftValuesByKey[ProviderAuthController.accountKey("env-1", "codex")].isNullOrEmpty(),
        )
        liveController.updateDraftValue("env-1", "codex", ProviderAuthController.FIELD_CALLBACK, "http://localhost:1455?code=CANCEL_ME")
        liveController.cancelSignIn("env-1", liveCodex)
        runCurrent()
        assertTrue(
            "Callback draft must be wiped on cancelSignIn even when RPC fails",
            liveController.uiState.value.draftValuesByKey[ProviderAuthController.accountKey("env-1", "codex")].isNullOrEmpty(),
        )
        liveController.updateDraftValue("env-1", "codex", "token", "sk-before-flow-change")
        // Reactive inbound HostFrame::Providers advances flow without manual syncNow() and wipes drafts
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            providersFrameJson(
                authFlow = JSONObject()
                    .put("instanceId", "codex")
                    .put("phase", "waiting")
                    .put("flowId", "flow-next")
                    .put("interaction", JSONObject().put("type", "terminal").put("id", "int-term").put("output", "Prompt").put("acceptsCallback", true)),
            ),
        )
        runCurrent()
        assertEquals("flow-next", liveController.uiState.value.environments["env-1"]!!.providers.single().effectiveAuthState.flowId)
        assertTrue(
            "Host-driven flow transition must reactively update controller and wipe stale drafts",
            liveController.uiState.value.draftValuesByKey[ProviderAuthController.accountKey("env-1", "codex")].isNullOrEmpty(),
        )
        liveController.updateDraftValue("env-1", "codex", ProviderAuthController.FIELD_TERMINAL, "ephemeral-otp")
        liveController.clearAllDrafts()
        assertTrue(liveController.uiState.value.draftValuesByKey.isEmpty())

        // Verify HotShellOverlayGoatCoreClient + CutoverGatedGoatCoreClient TRUE lazy resolution & caching
        ProviderAuthClientRegistry.resetForTesting()
        var lazyLive: LiveGoatCoreClient? = null
        val cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            cutoverState = cutoverState,
            underlyingProvider = {
                lazyLive ?: LiveGoatCoreClient(
                    penChannel = PenChannel.RELEASE,
                    bridge = bridge,
                    ioDispatcher = dispatcher,
                    alertContext = context,
                ).also { lazyLive = it }
            },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        val overlay = HotShellOverlayGoatCoreClient(
            gated = gated,
            cutoverState = cutoverState,
            hotShellWorkspace = MutableStateFlow(null),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        LiveSettingsSuiteRuntimeBindings.attach(context, overlay)
        try {
            val settingsVm = SettingsSuiteViewModel(service = overlay.settingsSuite)
            assertNull("Before lazy cutover resolves, controller must remain null (fail closed)", settingsVm.providerAuthController())
            cutoverState.value = CutoverMigrationState.NoLegacyData
            overlay.settingsSuite.loadSnapshot()
            runCurrent()
            val resolvedFromOverlay = overlay.providerAuthClient()
            assertNotNull("HotShellOverlayGoatCoreClient must resolve ProviderAuthClient after lazy cutover", resolvedFromOverlay)
            val c1 = settingsVm.providerAuthController()
            val c2 = settingsVm.providerAuthController()
            assertNotNull("SettingsSuiteViewModel must resolve ProviderAuthController for HotShellOverlayGoatCoreClient", c1)
            assertSame("SettingsSuiteViewModel must cache ProviderAuthController across recompositions", c1, c2)
        } finally {
            LiveSettingsSuiteRuntimeBindings.liveViewHttp = null
            LiveSettingsSuiteRuntimeBindings.cloudCalls = null
        }

        // Verify ANSI stripping and safe HTTP URL validation
        assertEquals("Paste code: ", ProviderAuthWireCodec.stripAnsi("\u001B[32mPaste code:\u001B[0m "))
        assertNull(ProviderAuthWireCodec.parseSafeHttpUrl("javascript:alert(1)"))
        assertEquals("https://auth.example.com/login", ProviderAuthWireCodec.parseSafeHttpUrl("https://auth.example.com/login"))
    }

    // ---- P1-C4: Live consumeUsageResetCredit RPC & resetCredits hydration ----

    @Test
    fun p1c4_consumeUsageResetCreditSendsRealRpcParsesAllOutcomesAndHydratesResetCredits() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = object : SecureSecretStore {
            private val map = java.util.concurrent.ConcurrentHashMap<String, String>()
            override fun getString(key: String): String? = map[key]
            override fun putString(key: String, value: String): Boolean { map[key] = value; return true }
            override fun remove(key: String): Boolean = map.remove(key) != null
            override fun contains(key: String): Boolean = map.containsKey(key)
        }
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject()
                    .put("environmentId", "env-1")
                    .put("label", "Mac Studio")
                    .put("nodeId", "node-1")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 }))
                    .put("deviceId", "phone-dev-1")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            ).toString(),
        )
        var nextResponse: Pair<Boolean, String> = true to JSONObject()
            .put("outcome", "reset")
            .put("warning", "Refreshed primary window.")
            .toString()
        bridge.rpcResponder = { sent ->
            if (sent.method == "provider.consumeResetCredit") nextResponse else true to "{}"
        }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            alertContext = context,
        )
        runCurrent()
        val socketId = live.runtime.pendingSockets["env-1"] ?: "pen-env-1-1"
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-1",
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame("env-1", socketId, """{"type":"phone_hello","environmentId":"env-1","label":"Mac"}""")
        // Hydrate providers frame with resetCredits so UsageAccountScreen gets real banked credit options
        bridge.emitInboundFrame(
            "env-1",
            socketId,
            providersFrameJson(
                authStatus = "authenticated",
                usage = JSONObject()
                    .put("providerInstanceId", "codex")
                    .put("status", "ready")
                    .put(
                        "windows",
                        JSONArray().put(
                            JSONObject().put("id", "5h").put("kind", "session").put("label", "5h").put("usedPercent", 100.0).put("exhausted", true),
                        ),
                    )
                    .put(
                        "resetCredits",
                        JSONObject()
                            .put("availableCount", 2)
                            .put("nextCreditId", "cred-1")
                            .put(
                                "options",
                                JSONArray().put(
                                    JSONObject()
                                        .put("creditId", "cred-1")
                                        .put("label", "Weekly reset")
                                        .put("description", "Clears the weekly window.")
                                        .put("availableCount", 2),
                                ),
                            ),
                    ),
            ),
        )
        runCurrent()

        val usageSnap = live.loadUsageSummary(UsageWindowRequest("2026-12-15", "2026-12-22", "UTC"), setOf("env-1"), refresh = false)
        assertTrue("loadUsageSummary must succeed for paired host (got $usageSnap)", usageSnap is CoreValueResult.Success)
        val resetCredits = (usageSnap as CoreValueResult.Success).value.environments
            .flatMap { it.limitGroups }
            .flatMap { it.accounts }
            .firstOrNull { it.accountId == "codex" }
            ?.resetCredits
        assertNotNull("HostFrame::Providers usage.resetCredits must hydrate onto UsageLimitAccount", resetCredits)
        assertEquals(2, resetCredits?.bankedCount)
        assertEquals("cred-1", resetCredits?.options?.firstOrNull()?.creditId)

        // 1. Instance-scoped reset -> RESET
        val resetRes = live.consumeUsageResetCredit("env-1", "codex", "cred-1") as CoreValueResult.Success
        assertEquals(UsageResetCreditStatus.RESET, resetRes.value.status)
        assertEquals("Refreshed primary window.", resetRes.value.warning)
        val sent1 = bridge.sentRpcs.last { it.method == "provider.consumeResetCredit" }
        assertEquals("codex", JSONObject(sent1.paramsJson).getString("instanceId"))
        assertEquals("cred-1", JSONObject(sent1.paramsJson).getString("creditId"))

        // 2. Source-scoped hub credit -> ALREADY_REDEEMED
        nextResponse = true to JSONObject().put("outcome", "alreadyRedeemed").toString()
        val hubRes = live.consumeUsageResetCredit("env-1", "hub:pool-1:acct-9", "cred-9") as CoreValueResult.Success
        assertEquals(UsageResetCreditStatus.ALREADY_REDEEMED, hubRes.value.status)
        val sent2 = JSONObject(bridge.sentRpcs.last().paramsJson)
        assertEquals("pool-1", sent2.getString("sourceId"))
        assertEquals("acct-9", sent2.getString("accountId"))
        assertEquals("cred-9", sent2.getString("creditId"))

        // 3. NO_CREDIT & NOTHING_TO_RESET outcomes
        nextResponse = true to JSONObject().put("outcome", "noCredit").toString()
        assertEquals(UsageResetCreditStatus.NO_CREDIT, (live.consumeUsageResetCredit("env-1", "codex", null) as CoreValueResult.Success).value.status)
        nextResponse = true to JSONObject().put("outcome", "nothingToReset").toString()
        assertEquals(UsageResetCreditStatus.NOTHING_TO_RESET, (live.consumeUsageResetCredit("env-1", "codex", null) as CoreValueResult.Success).value.status)

        // 4. Hub/source-scoped accountId with null creditId fails validation BEFORE sending any RPC
        val rpcCountBefore = bridge.sentRpcs.size
        val missingCreditId = live.consumeUsageResetCredit("env-1", "hub:pool-1:acct-9", null)
        assertTrue("Source-scoped reset credit without creditId must fail validation", missingCreditId is CoreValueResult.Failure)
        assertEquals("Must not send malformed instanceId RPC for source-scoped account without creditId", rpcCountBefore, bridge.sentRpcs.size)

        // 5. Malformed response lacking `outcome` fails honestly (never fakes RESET)
        nextResponse = true to JSONObject().put("ok", true).toString()
        val malformed = live.consumeUsageResetCredit("env-1", "codex", null)
        assertTrue("Response without outcome must fail honestly", malformed is CoreValueResult.Failure)

        // 6. Explicit unknown_method host rejection fails honestly with isUnavailable=true
        bridge.rpcResponder = null
        val prevCount = bridge.sentRpcs.size
        val deferredUnsupported = async { live.consumeUsageResetCredit("env-1", "codex", null) }
        runCurrent()
        assertEquals(prevCount + 1, bridge.sentRpcs.size)
        val reqId = bridge.sentRpcs.last().requestId
        bridge.emitChange(
            NativeClientChange(
                revision = 99L,
                kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                environmentId = "env-1",
                requestId = reqId,
                method = "provider.consumeResetCredit",
                ok = false,
                errorCodeText = "unknown_method",
                errorMessage = "Unknown method",
            ),
        )
        runCurrent()
        val rejected = deferredUnsupported.await()
        assertTrue("unknown_method must return Failure with isUnavailable=true (got $rejected)", rejected is CoreValueResult.Failure && rejected.isUnavailable)

        // 7. Disconnected host fails closed with isUnavailable=true
        val offline = live.consumeUsageResetCredit("env-offline", "codex", null)
        assertTrue(offline is CoreValueResult.Failure && offline.isUnavailable)
    }
}
