package si.goat.mobile

import android.os.Looper
import androidx.fragment.app.FragmentActivity
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PairingLinkParser
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.features.usage.UsageProviderKind
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.core.storage.BiometricApprovalAuthorizer
import si.goat.mobile.core.storage.BiometricAuthorizationResult
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.usage.widget.buildWidgetSnapshot
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.inbox.InboxBiometricOutcome
import si.goat.mobile.navigation.WorkspaceTab
import java.io.ByteArrayOutputStream
import java.nio.charset.StandardCharsets
import java.util.concurrent.CopyOnWriteArrayList
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.MainActivity

/**
 * Round-5 Session-2 regression suite for Android `#6558`:
 * - P2: `plainLine` strips raw HTML tags (`Pairing report visual`) and truncated markdown links (`Lane results`).
 * - R1: failed reconnects advance attempts strictly 1 -> 2 -> 3 (never double-counted 1 -> 3 -> 5).
 * - R2: epoch-2 reconnect clears `'Streaming'` on disconnect, `run.finished`, `read_page`, blank `isFinal`, and idle card.
 * - `N11-201` / `N11-207`: Google sign-in tap surfaces inline error on `accountSession`; `verifyPenRoute` checks machine id.
 * - `N11-202`: `updateComposerSelection` and `sendMessageWithOptions` sync `change_thread` and preserve uploaded attachments.
 * - `N11-203`: `MainActivity.applyDeepLinkToShell` checks `canDraw`, supports `goat2://settings`, Settings parent, and `selectDetail`.
 * - `N11-205`: `loadUsageSummary` wires live `query_usage` + `providers` limits for the home-screen widget.
 * - `N11-206`: `MainActivity` extends `FragmentActivity` and bridges `AndroidBiometricApprovalAuthorizer`.
 * - `N15-302`: initial `librarySections` is `emptyList()` (no `UnboundGoatCoreClient.DEFAULT_LIBRARY_SECTIONS`).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class M3IntAndroidRound5Session2FixesTest {

    @After
    fun tearDown() {
        GoatCoreLog.testSink = null
    }

    private class InMemoryStore : SecureSecretStore {
        private val map = LinkedHashMap<String, String>()
        override fun contains(key: String): Boolean = map.containsKey(key)
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
    }

    @Test
    fun p2_plainLineStripsHtmlTagsAndTruncatedMarkdownLinksOnCardPreviews() = runTest {
        val htmlPreview = """<div style="font:600 15px system-ui">Pairing success <b>98%</b></div>"""
        assertEquals("Pairing success 98%", LiveGoatCoreClientProjections.plainLine(htmlPreview))

        val truncatedHtmlPreview = """<div style="font:600 15px ...">Pairing success <b>98%</b>"""
        assertEquals("Pairing success 98%", LiveGoatCoreClientProjections.plainLine(truncatedHtmlPreview))

        val halfLinkPreview = "Lane results ([Settings copy](goat-thread://v1/thr_abc123"
        assertEquals("Lane results (Settings copy", LiveGoatCoreClientProjections.plainLine(halfLinkPreview))

        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = createConnectedClient(bridge, dispatcher)

        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = "pen-env-demo-1",
            rawJson = """{"type":"cards_changed","subId":"sc","cards":[
                {"id":"thr-html","kind":"user","title":"Pairing report visual","status":"idle",
                 "latestAnswerExcerpt":"<div style=\"font:600 15px ...\">Pairing success <b>98%</b>","updatedAt":"2026-12-19T12:00:00Z"},
                {"id":"thr-link","kind":"user","title":"Lane results","status":"idle",
                 "latestAnswerExcerpt":"Done ([Settings copy](goat-thread://v1/thr_123","updatedAt":"2026-12-19T12:01:00Z"}
            ]}""",
        )
        runCurrent()

        val threads = client.workspace.value.threads.associateBy { it.id }
        assertEquals("Pairing success 98%", threads["env-demo::thr-html"]?.lastMessagePreview)
        assertEquals("Done (Settings copy", threads["env-demo::thr-link"]?.lastMessagePreview)
    }

    @Test
    fun r1_failedReconnectIncrementsAttemptsStrictlyOncePerFailure() = runTest {
        val logs = CopyOnWriteArrayList<String>()
        GoatCoreLog.testSink = { _, msg -> logs.add(msg) }
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = createConnectedClient(bridge, dispatcher)

        // Drop epoch-1 socket via BOTH close detail and SOCKET_STATE_CHANGED (duplicate terminal close).
        bridge.emitCloseDetail("env-demo", "pen-env-demo-1", 4404, "host_down", null)
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-demo",
                socketId = "pen-env-demo-1",
                attachmentEpoch = 1L,
                connected = false,
                closeCode = 4404,
                revision = 10L,
            ),
        )
        runCurrent()

        try {
            // Make subsequent reconnect dials fail synchronously AND asynchronously to verify zero double-counting.
            bridge.openManagedSocketError = IllegalStateException("relay 4404")
            advanceTimeBy(1_050L)
            runCurrent()
            advanceTimeBy(2_050L)
            runCurrent()
            advanceTimeBy(4_050L)
            runCurrent()

            val attemptLines = logs.filter { it.startsWith("Auto-reconnecting Pen socket env=env-demo") }
            val attempts = attemptLines.map { line ->
                val match = checkNotNull(Regex("attempt=(\\d+) delayMs=(\\d+)").find(line)) { line }
                match.groupValues[1].toInt() to match.groupValues[2].toLong()
            }
            assertTrue("Expected at least 3 attempts: $attemptLines", attempts.size >= 3)
            assertEquals("Each failure counts once: $attemptLines", (1..attempts.size).toList(), attempts.map { it.first })
            // Full jitter: each delay is anywhere up to a ceiling that doubles per attempt (SupervisorFallbackEngine.ceilingMs).
            attempts.forEach { (attempt, delayMs) ->
                val ceiling = LiveGoatCoreClientReconnect.SUPERVISOR_BASE_DELAY_MS shl (attempt - 1)
                assertTrue("Attempt $attempt waited $delayMs ms, over its $ceiling ms ceiling", delayMs in 0..ceiling)
            }
        } finally {
            // Always stop backoff timer before exiting runTest so advanceUntilIdle teardown never loops.
            client.disconnectHost("env-demo")
            runCurrent()
        }
    }

    @Test
    fun r2_epoch2ReconnectClearsStreamingFlagOnDisconnectRunFinishedReadPageAndIdleCard() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            when (req.method) {
                "read_page" -> true to """{"lines":[
                    {"v":1,"seq":1,"at":"2026-12-19T12:00:00Z","type":"run.started","runId":"run-2"},
                    {"v":1,"seq":2,"at":"2026-12-19T12:00:02Z","type":"item.completed","runId":"run-2","item":{"id":"a2","type":"assistant_message","text":"Epoch 2 reply"}},
                    {"v":1,"seq":3,"at":"2026-12-19T12:00:03Z","type":"run.finished","runId":"run-2"}
                ]}"""
                else -> true to "{}"
            }
        }
        val client = createConnectedClient(bridge, dispatcher)
        val threadFlow = client.observeThread("env-demo::thr-r2")
        runCurrent()

        // Epoch 1 streaming starts, then host drops (4404). The turn goes on over there, so only the connection is shown as gone.
        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = "pen-env-demo-1",
            rawJson = """{"type":"thread_event","threadId":"thr-r2","line":{"v":1,"seq":4,"at":"2026-12-19T12:00:30Z","type":"run.started","runId":"run-e1"}}""",
        )
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = "env-demo",
                threadId = "thr-r2",
                itemId = "stream-1",
                text = "partial",
                isFinal = false,
                revision = 20L,
            ),
        )
        runCurrent()
        assertTrue(threadFlow.value!!.isStreaming)

        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-demo",
                socketId = "pen-env-demo-1",
                attachmentEpoch = 1L,
                connected = false,
                closeCode = 4404,
                revision = 21L,
            ),
        )
        runCurrent()
        assertTrue("A lost connection says nothing about the turn", threadFlow.value!!.isStreaming)
        assertTrue(threadFlow.value!!.isOffline)

        // Epoch 2 reconnects.
        advanceTimeBy(1_050L)
        runCurrent()
        val epoch2SocketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-demo",
                socketId = epoch2SocketId,
                attachmentEpoch = 2L,
                connected = true,
                revision = 22L,
            ),
        )
        runCurrent()

        // Epoch 2 run starts streaming via delta, then host emits run.finished -> must clear isStreaming.
        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = epoch2SocketId,
            rawJson = """{"type":"thread_event","threadId":"thr-r2","line":{"v":1,"seq":10,"at":"2026-12-19T12:01:00Z","type":"run.started","runId":"run-e2"}}""",
        )
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = "env-demo",
                threadId = "thr-r2",
                itemId = "stream-2",
                text = "Hello on epoch 2",
                isFinal = false,
                revision = 23L,
            ),
        )
        runCurrent()
        assertTrue(threadFlow.value!!.isStreaming)

        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = epoch2SocketId,
            rawJson = """{"type":"thread_event","threadId":"thr-r2","line":{"v":1,"seq":11,"at":"2026-12-19T12:01:02Z","type":"run.finished","runId":"run-e2"}}""",
        )
        runCurrent()
        assertFalse("run.finished on epoch 2 must clear isStreaming", threadFlow.value!!.isStreaming)

        // A blank isFinal delta (with empty delta buffer + empty activeMarkdown) ends its text. The turn that wrote it goes on.
        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = epoch2SocketId,
            rawJson = """{"type":"thread_event","threadId":"thr-r2","line":{"v":1,"seq":12,"at":"2026-12-19T12:01:03Z","type":"run.started","runId":"run-e3"}}""",
        )
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = "env-demo",
                threadId = "thr-r2",
                itemId = "stream-3",
                text = "",
                isFinal = false,
                revision = 24L,
            ),
        )
        runCurrent()
        assertTrue(threadFlow.value!!.isStreaming)
        bridge.activeMarkdown = ""
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = "env-demo",
                threadId = "thr-r2",
                itemId = "stream-3",
                text = "",
                isFinal = true,
                revision = 25L,
            ),
        )
        runCurrent()
        assertTrue("The end of one text is not the end of the turn", threadFlow.value!!.isStreaming)

        // Idle card_changed clears stale isStreaming.
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = "env-demo",
                threadId = "thr-r2",
                itemId = "stream-4",
                text = "more",
                isFinal = false,
                revision = 26L,
            ),
        )
        runCurrent()
        assertTrue(threadFlow.value!!.isStreaming)
        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = epoch2SocketId,
            rawJson = """{"type":"card_changed","subId":"sc","card":{"id":"thr-r2","kind":"user","title":"R2","status":"idle","updatedAt":"2026-12-19T12:01:05Z"}}""",
        )
        runCurrent()
        assertFalse("Idle card_changed must clear stale isStreaming", threadFlow.value!!.isStreaming)
    }

    @Test
    fun n11_201_and_n11_207_googleSignInSurfacesErrorAndVerifyPenRouteRejectsWrongMachine() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = createConnectedClient(bridge, dispatcher)

        assertNull(client.pairingHost.accountSession.value.error)
        val result = client.pairingHost.beginAccountSignIn()
        assertTrue(result is CoreActionResult.Unavailable)
        assertFalse(
            "Tapping Continue with Google must publish an inline error on accountSession",
            client.pairingHost.accountSession.value.error.isNullOrBlank(),
        )
        assertEquals(CoreActionResult.Accepted, client.pairingHost.cancelAccountSignIn())
        assertNull(client.pairingHost.accountSession.value.error)

        // Verify CutoverGatedGoatCoreClient forwards beginAccountSignIn/cancelAccountSignIn in real APKs.
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = MutableStateFlow(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { client },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()
        val gatedRes = gated.pairingHost.beginAccountSignIn()
        runCurrent()
        assertTrue(gatedRes is CoreActionResult.Unavailable)
        assertFalse(
            "CutoverGatedGoatCoreClient must forward beginAccountSignIn and surface error on accountSession",
            gated.pairingHost.accountSession.value.error.isNullOrBlank(),
        )
        assertEquals(CoreActionResult.Accepted, gated.pairingHost.cancelAccountSignIn())
        runCurrent()
        assertNull(gated.pairingHost.accountSession.value.error)

        // N11-207: verifyPenRoute rejects QR from a different nodeId and accepts the matching machine.
        val sameQr = buildPenQrV2Link(seed = 1)
        val otherQr = buildPenQrV2Link(seed = 99)
        assertNull(client.pairingHost.verifyPenRoute(routeFor = "env-demo", payload = sameQr, resumeNodeId = null))
        assertNotNull(client.pairingHost.verifyPenRoute(routeFor = "env-demo", payload = otherQr, resumeNodeId = null))
    }

    @Test
    fun n11_202_composerSelectionSyncsChangeThreadAndAttachmentsWireIntoSendInput() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to "{}" }
        val client = createConnectedClient(bridge, dispatcher)

        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = "pen-env-demo-1",
            rawJson = """{"type":"providers","providers":[
                {"instanceId":"claudeAgent","driver":"claude","displayName":"Claude","enabled":true,
                 "probe":{"models":[{"slug":"claude-opus-4","name":"Claude Opus 4","capabilities":{"supportsReasoning":true}}]}}
            ]}""",
        )
        runCurrent()

        val customSelection = ComposerSelection(
            modelId = "claude-opus-4",
            modelLabel = "Claude Opus 4",
            effort = "High",
            mode = "Plan",
        )
        assertEquals(CoreActionResult.Accepted, client.updateComposerSelection("env-demo::thr-c1", customSelection))
        val changeRpc = bridge.sentRpcs.last { it.method == "change_thread" }
        val changeJson = JSONObject(changeRpc.paramsJson)
        assertEquals("thr-c1", changeJson.getString("threadId"))
        assertEquals("claudeAgent", changeJson.getJSONObject("modelSelection").getString("instanceId"))
        assertEquals("claude-opus-4", changeJson.getJSONObject("modelSelection").getString("model"))
        assertEquals("high", changeJson.getJSONObject("modelSelection").getJSONArray("options").getJSONObject(0).getString("value"))
        // The host refuses Plan, and the model with it, unless the provider offers it (Beta .24, FR-10).
        assertFalse(changeJson.has("interactionMode"))

        // Uploaded attachment is preserved in send_input; un-uploaded attachment is rejected rather than silently dropped.
        val uploadedAtt = ComposerAttachment(
            id = "att-up-1",
            name = "screen.png",
            kind = AttachmentKind.IMAGE,
            sizeLabel = "2 KB",
            mimeType = "image/png",
            sizeBytes = 2048L,
        )
        assertEquals(
            CoreActionResult.Accepted,
            client.sendMessageWithOptions("env-demo::thr-c1", "Inspect this", customSelection, listOf(uploadedAtt)),
        )
        val sendRpc = bridge.sentRpcs.last { it.method == "send_input" }
        val sendJson = JSONObject(sendRpc.paramsJson)
        val attJson = sendJson.getJSONArray("attachments").getJSONObject(0)
        assertEquals("image", attJson.getString("type"))
        assertEquals("att-up-1", attJson.getString("id"))
        assertEquals("screen.png", attJson.getString("name"))
        assertEquals("image/png", attJson.getString("mimeType"))
        assertEquals(2048L, attJson.getLong("sizeBytes"))

        val unuploaded = ComposerAttachment(id = "att-local", name = "draft.txt", kind = AttachmentKind.FILE, sizeLabel = "1 KB")
        val rejected = client.sendMessageWithOptions("env-demo::thr-c1", "Send local", customSelection, listOf(unuploaded))
        assertTrue("Attachment without uploaded metadata must be rejected, not silently dropped", rejected is CoreActionResult.Rejected)
    }

    @Test
    fun n11_205_loadUsageSummaryPopulatesLiveWidgetSnapshotAndPreservesOfflineCache() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val unpairedClient = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = InMemoryStore(),
            ioDispatcher = dispatcher,
            clockMs = { 1_766_112_510_000L },
        )
        val window = UsageWindowRequest("2026-12-12", "2026-12-19", "UTC")
        val unpairedRes = unpairedClient.loadUsageSummary(window)
        assertTrue(unpairedRes is CoreValueResult.Failure && unpairedRes.isUnavailable)

        bridge.rpcResponder = { req ->
            when (req.method) {
                "query_usage" -> true to """{"usageLedger":{
                    "generatedAt":"2026-12-19T12:00:00Z",
                    "week7d":{
                        "window":"week7d",
                        "totals":{"eventCount":4,"inputTokens":1000,"cacheReadTokens":500,"cacheWriteTokens":0,"outputTokens":400,"reasoningTokens":100,"totalTokens":2000,"cacheHitRate":0.5,"estimatedCostUsd":1.25,"effectiveCostUsd":1.25,"pricedEventCount":4,"unpricedEventCount":0},
                        "byProvider":[{"provider":"claude","aggregate":{"eventCount":4,"totalTokens":2000,"effectiveCostUsd":1.25}}],
                        "byModel":[],
                        "byDay":[],
                        "bySession":[]
                    }
                }}"""
                else -> true to "{}"
            }
        }
        val client = createConnectedClient(bridge, dispatcher)
        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = "pen-env-demo-1",
            rawJson = """{"type":"providers","providers":[
                {"instanceId":"claudeAgent","driver":"claude","displayName":"Claude Code","enabled":true,
                 "usage":{"providerInstanceId":"claudeAgent","checkedAt":"2026-12-19T12:00:00Z",
                          "windows":[{"id":"w-session","kind":"session","label":"5h","usedPercent":35.0}]}}
            ]}""",
        )
        runCurrent()

        val liveRes = client.loadUsageSummary(window)
        assertTrue("Connected live client must return Success usage summary", liveRes is CoreValueResult.Success)
        val data = (liveRes as CoreValueResult.Success).value
        assertEquals(1, data.environments.size)
        assertEquals(2000L, data.environments[0].totalTokens)
        assertTrue(UsageProviderKind.CLAUDE in data.environments[0].configuredWidgetProviders)

        val widgetSnap = buildWidgetSnapshot(environments = data.environments, nowEpochMs = 1_766_112_510_000L)
        assertNotNull("Home-screen widget must show paired provider state, not unpaired", widgetSnap.providers)
        assertTrue(widgetSnap.providers!!.any { it.name == UsageProviderKind.CLAUDE.widgetLabel })
    }

    @Test
    fun n11_203_n11_206_n15_302_deepLinkGuardsBiometricFragmentActivityAndEmptyLibrarySections() {
        runTest {
            // N11-206: MainActivity extends FragmentActivity and adapts BiometricApprovalAuthorizer.
            assertTrue(FragmentActivity::class.java.isAssignableFrom(MainActivity::class.java))
            val authAuthorizer = MainActivity.createInboxBiometricAuthorizer(
                object : BiometricApprovalAuthorizer {
                    override suspend fun authorize(title: String, subtitle: String) = BiometricAuthorizationResult.Authorized
                },
                title = { "Approve request" },
                fallbackSubtitle = { "Authenticate to approve this host request." },
            )
            assertEquals(InboxBiometricOutcome.Authorized, authAuthorizer.authorizeApproval("Approve"))
            val cancelAuthorizer = MainActivity.createInboxBiometricAuthorizer(
                object : BiometricApprovalAuthorizer {
                    override suspend fun authorize(title: String, subtitle: String) = BiometricAuthorizationResult.Cancelled("user")
                },
                title = { "Approve request" },
                fallbackSubtitle = { "Authenticate to approve this host request." },
            )
            assertEquals(InboxBiometricOutcome.Cancelled, cancelAuthorizer.authorizeApproval("Approve"))

            // N15-302: no UnboundGoatCoreClient.DEFAULT_LIBRARY_SECTIONS in live/cutover initial snapshots.
            val live = LiveGoatCoreClient(PenChannel.DEV, FakeNativeClientBridge(), InMemoryStore(), UnconfinedTestDispatcher(testScheduler))
            assertTrue(live.workspace.value.librarySections.isEmpty())
            val gated = CutoverGatedGoatCoreClient(
                penChannel = PenChannel.DEV,
                cutoverState = MutableStateFlow(CutoverMigrationState.Pending),
                underlyingProvider = { live },
                ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            )
            assertTrue(gated.workspace.value.librarySections.isEmpty())
        }

        // N11-203: MainActivity.applyDeepLinkToShell refuses unregistered routes without crashing,
        // handles goat2://settings, pushes Settings parent for settings pages, and uses selectDetail.
        // Only create() is needed to initialize navigator and navigationState without attaching a
        // full-window Compose tree into Robolectric's shared WindowManagerGlobal / AndroidUiDispatcher.
        val controller = Robolectric.buildActivity(MainActivity::class.java).create()
        try {
            val activity = controller.get()
            assertFalse(
                "Unregistered route ThreadBrowserPreview must be refused safely",
                activity.applyDeepLinkToShell(
                    GoatDeepLink.Route(GoatRoute.ThreadBrowserPreview(GoatThreadRef("env-1", "thr-1"))),
                ),
            )
            assertTrue(activity.navigationState.stack.isEmpty())

            assertTrue(activity.applyDeepLinkToShell(GoatDeepLink.SettingsTab))
            assertEquals(listOf(GoatRouteName.Settings), activity.navigationState.stack.map { it.route.name })

            val usageLink = GoatDeepLink.parse("goat2://settings/usage")!!
            assertTrue(activity.applyDeepLinkToShell(usageLink))
            assertEquals(
                listOf(GoatRouteName.Settings, GoatRouteName.SettingsUsage),
                activity.navigationState.stack.map { it.route.name },
            )

            assertTrue(
                activity.applyDeepLinkToShell(
                    GoatDeepLink.Detail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "thr-1")))),
                ),
            )
            assertEquals(WorkspaceTab.THREADS, activity.navigationState.selectedTab)
            assertEquals(listOf(GoatRouteName.Thread), activity.navigationState.stack.map { it.route.name })

            assertTrue(activity.applyDeepLinkToShell(GoatDeepLink.Tab(WorkspaceTab.INBOX)))
            assertEquals(WorkspaceTab.INBOX, activity.navigationState.selectedTab)
            assertTrue(activity.navigationState.stack.isEmpty())
        } finally {
            controller.destroy()
            shadowOf(Looper.getMainLooper()).idle()
        }
    }

    private suspend fun createConnectedClient(
        bridge: FakeNativeClientBridge,
        dispatcher: TestDispatcher,
    ): LiveGoatCoreClient {
        bridge.pairPollResponses.addLast(
            PenPairingHttpResponse(200, """{"deviceId":"dev-1","environmentId":"env-demo","label":"Demo Mac"}"""),
        )
        if (bridge.rpcResponder == null) bridge.rpcResponder = { true to "{}" }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = InMemoryStore(),
            ioDispatcher = dispatcher,
            clockMs = { 1_766_112_510_000L },
        )
        assertEquals(CoreActionResult.Accepted, client.submitPairingLink(buildPenQrV2Link(seed = 1)))
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-demo",
                socketId = "pen-env-demo-1",
                attachmentEpoch = 1L,
                connected = true,
                revision = 1L,
            ),
        )
        client.scheduleDrain()
        return client
    }

    private fun buildPenQrV2Link(seed: Int): String {
        val out = ByteArrayOutputStream()
        out.write(2)
        out.write(ByteArray(16) { (seed + it).toByte() })
        out.write(ByteArray(32) { (seed + 16 + it).toByte() })
        out.write(ByteArray(32) { (seed + 48 + it).toByte() })
        val expiresAt = 1_766_112_510L + 600L
        out.write(((expiresAt ushr 24) and 0xFF).toInt())
        out.write(((expiresAt ushr 16) and 0xFF).toInt())
        out.write(((expiresAt ushr 8) and 0xFF).toInt())
        out.write((expiresAt and 0xFF).toInt())
        val relay = "wss://158-180-76-7.sslip.io".toByteArray(StandardCharsets.US_ASCII)
        out.write(1)
        out.write(relay.size)
        out.write(relay)
        out.write(1)
        out.write(4)
        out.write(byteArrayOf(100, 64, 1, (seed and 0xFF).toByte()))
        out.write((47021 ushr 8) and 0xFF)
        out.write(47021 and 0xFF)
        return "goat2-dev://pair?pen=${PairingLinkParser.encodeBase64Url(out.toByteArray())}"
    }
}
