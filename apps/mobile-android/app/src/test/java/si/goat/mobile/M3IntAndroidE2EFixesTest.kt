package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PairingLinkParser
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import java.io.ByteArrayOutputStream
import java.nio.charset.StandardCharsets
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.GoatNativeApplication

/**
 * Regression suite proving all root causes from the first real-hub E2E run (`34cfa46a1b74`) are
 * fixed:
 * 1. Startup observability log line naming the active client & exact unavailability reason.
 * 2. Lock-free [CutoverGatedGoatCoreClient] initialization (no synchronized monitor contention).
 * 3. Stable phone Noise identity even when `secretStore` is unavailable + idempotent re-submit of
 *    an already-paired QR invite (preventing `ERR_PEN_REFUSED (4401)`).
 * 4. Real `HostFrame` projection (`card_changed`, `inbox` single & multi-part, `thread_event_batch`
 *    with unwrapped `item.completed` and `request.resolved`), `ping -> pong` keepalive, and
 *    auto-reconnect after non-revoked disconnects.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class M3IntAndroidE2EFixesTest {

    @After
    fun tearDown() {
        GoatCoreLog.testSink = null
    }

    @Test
    fun finding1_startupLogsActiveClientAndUnavailabilityReason() {
        val logs = CopyOnWriteArrayList<String>()
        GoatCoreLog.testSink = { _, msg -> logs.add(msg) }

        val app = RuntimeEnvironment.getApplication() as GoatNativeApplication
        val client = app.coreClient
        assertEquals(PenChannel.fromBuildConfig(), client.penChannel)
        if (!UniFFINativeClientBridge.isAvailable()) {
            assertTrue(
                "Expected startup status log line in $logs",
                logs.any { it.contains("Active core client: UnboundGoatCoreClient") && it.contains("reason=") },
            )
            assertTrue(app.lastCoreStartupStatus.contains("Active core client:"))
        } else {
            assertTrue(client is CutoverGatedGoatCoreClient)
            assertEquals("available", UniFFINativeClientBridge.availabilityDiagnostic())
        }
    }

    @Test
    fun finding2_cutoverGateResolvesOnceOffMainWithoutSynchronizedContention() =
        runTest(UnconfinedTestDispatcher()) {
            val cutoverFlow = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Running)
            val invocations = AtomicInteger(0)
            val dispatcher = UnconfinedTestDispatcher(testScheduler)
            val gated = CutoverGatedGoatCoreClient(
                penChannel = PenChannel.DEV,
                cutoverState = cutoverFlow,
                underlyingProvider = {
                    invocations.incrementAndGet()
                    LiveGoatCoreClient(
                        penChannel = PenChannel.DEV,
                        bridge = FakeNativeClientBridge(),
                        ioDispatcher = dispatcher,
                    )
                },
                scope = backgroundScope,
                ioDispatcher = dispatcher,
            )

            assertEquals(0, invocations.get())
            cutoverFlow.value = CutoverMigrationState.NoLegacyData
            assertEquals(1, invocations.get())
            // Repeated observations must hit the lock-free StateFlow without re-invoking provider.
            gated.observeThread("env-dev::thr-1")
            gated.observeStreamingDelta("env-dev::thr-1")
            assertEquals(1, invocations.get())
        }

    @Test
    fun finding4_identityCachedWithoutSecretStoreAndDuplicateInviteDoesNotRedial4401() =
        runTest(UnconfinedTestDispatcher()) {
            val nowSec = 1_800_000_000L
            val qrLink = buildPenQrV2Link(
                relay = "wss://158-180-76-7.sslip.io",
                directIpv4 = byteArrayOf(100, 64, 1, 22),
                directPort = 47021,
                expiresAtSeconds = nowSec + 300L,
            )
            val bridge = FakeNativeClientBridge()
            bridge.pairPollResponses.addLast(
                PenPairingHttpResponse(
                    200,
                    """{"deviceId":"dev-emu","environmentId":"env-demo-mac","label":"Demo Mac"}""",
                ),
            )
            // secretStore == null simulates Keystore/EncryptedSharedPreferences unavailability:
            // previously every reconnect generated a brand-new random Noise key causing 4401!
            val client = LiveGoatCoreClient(
                penChannel = PenChannel.DEV,
                bridge = bridge,
                secretStore = null,
                ioDispatcher = UnconfinedTestDispatcher(testScheduler),
                clockMs = { nowSec * 1000L },
            )

            assertEquals(CoreActionResult.Accepted, client.submitPairingLink(qrLink))
            assertEquals(1, bridge.pairOpenCount)
            assertEquals(1, bridge.openedManagedSockets.size)
            val firstNoiseKey = bridge.openedManagedSockets.first().second.localNoiseKeyB64

            // Re-submitting the exact same already-paired invite MUST NOT redial pairOpen (4401).
            bridge.pairOpenError = IllegalStateException("code=ERR_PEN_REFUSED, detail=ERR_PEN_REFUSED: the node refused this phone (4401)")
            assertEquals(CoreActionResult.Accepted, client.submitPairingLink(qrLink))
            assertEquals(1, bridge.pairOpenCount)

            // Reconnecting MUST reuse the exact same phone Noise key (never regenerating a second key).
            assertEquals(CoreActionResult.Accepted, client.reconnectActiveHost())
            assertEquals(2, bridge.openedManagedSockets.size)
            assertEquals(firstNoiseKey, bridge.openedManagedSockets[1].second.localNoiseKeyB64)
            assertEquals(1, bridge.newIdentityCount)
        }

    @Test
    fun finding4a_pingFrameTriggersImmediatePongKeepalive() =
        runTest(UnconfinedTestDispatcher()) {
            val (bridge, _) = createPairedConnectedClient(UnconfinedTestDispatcher(testScheduler))
            val pong = UniFFIPenSocketProxy.buildPongReplyIfPing("""{"type":"ping","at":"2026-12-19T02:49:00Z"}""")
            assertTrue(pong != null && pong.contains("\"pong\"") && pong.contains("2026-12-19T02:49:00Z"))
            bridge.emitInboundFrame("env-demo-mac", "pen-env-demo-mac-1", """{"type":"ping","at":"2026-12-19T02:49:00Z"}""")
            assertTrue(bridge.sentRawTextFrames.any { it.second.contains("\"type\":\"pong\"") })
        }

    @Test
    fun finding4b_cardChangedHostFramesPopulateAll17Threads() =
        runTest(UnconfinedTestDispatcher()) {
            val (bridge, client) = createPairedConnectedClient(UnconfinedTestDispatcher(testScheduler))
            for (i in 1..17) {
                val cardFrame = JSONObject().apply {
                    put("type", "card_changed")
                    put("subId", "sub-cards")
                    put(
                        "card",
                        JSONObject().apply {
                            put("id", "thr-$i")
                            put("kind", "user")
                            put("title", "Seed Thread $i")
                            put("projectId", "goat-demo")
                            put("status", if (i == 1) "needs_you" else "idle")
                            put("latestAnswerExcerpt", "Summary $i")
                            put("updatedAt", "2026-12-19T02:48:30Z")
                            put("openAsks", if (i <= 2) 1 else 0)
                        },
                    )
                }.toString()
                bridge.emitInboundFrame("env-demo-mac", "pen-env-demo-mac-1", cardFrame)
            }
            bridge.emitInboundFrame("env-demo-mac", "pen-env-demo-mac-1", """{"type":"cards_caught_up","subId":"sub-cards","cursor":{}}""")
            assertEquals(17, client.workspace.value.threads.size)
        }

    @Test
    fun finding4c_inboxHostFramePopulatesItemsAndDispatchesResolveRequest() =
        runTest(UnconfinedTestDispatcher()) {
            val (bridge, client) = createPairedConnectedClient(UnconfinedTestDispatcher(testScheduler))
            val inboxFrame = JSONObject().apply {
                put("type", "inbox")
                put("subId", "sub-inbox")
                put(
                    "items",
                    JSONArray().apply {
                        put(
                            JSONObject().apply {
                                put("id", "dec-approve-1")
                                put("source", "pending_request")
                                put("kind", "approval")
                                put("title", "Run git status")
                                put("context", "git status --short")
                                put("status", "open")
                                put("createdAt", "2026-12-19T02:48:30Z")
                                put("updatedAt", "2026-12-19T02:48:30Z")
                                put(
                                    "pending",
                                    JSONObject().apply {
                                        put("threadId", "thr-1")
                                        put("requestId", "req-approve-1")
                                        put("questions", JSONArray())
                                        put("approval", JSONObject().apply { put("kind", "command"); put("prompt", "git status") })
                                    },
                                )
                            },
                        )
                        put(
                            JSONObject().apply {
                                put("id", "dec-q-2")
                                put("source", "pending_request")
                                put("kind", "question")
                                put("title", "Target environment?")
                                put("context", "Choose deploy target")
                                put("status", "open")
                                put("createdAt", "2026-12-19T02:48:31Z")
                                put("updatedAt", "2026-12-19T02:48:31Z")
                                put(
                                    "pending",
                                    JSONObject().apply {
                                        put("threadId", "thr-2")
                                        put("requestId", "req-q-2")
                                        put(
                                            "questions",
                                            JSONArray().apply {
                                                put(JSONObject().apply { put("id", "env_choice"); put("question", "Staging or Prod?") })
                                            },
                                        )
                                    },
                                )
                            },
                        )
                    },
                )
            }.toString()
            bridge.emitInboundFrame("env-demo-mac", "pen-env-demo-mac-1", inboxFrame)
            assertEquals("Expected 2 open inbox items from HostFrame::Inbox", 2, client.workspace.value.inboxItems.size)
            assertEquals("Expected needsYouCount=2", 2, client.workspace.value.needsYouCount)
            assertEquals("Expected first inbox item kind APPROVAL", InboxItemKind.APPROVAL, client.workspace.value.inboxItems[0].kind)
            assertEquals("Expected second inbox item kind QUESTION", InboxItemKind.QUESTION, client.workspace.value.inboxItems[1].kind)

            val approveRes = client.respondToInboxItem("dec-approve-1", true)
            assertEquals("Expected respondToInboxItem to succeed online (not QueuedOffline)", CoreActionResult.Accepted, approveRes)
            val approveParams = JSONObject(bridge.sentRpcs.last { it.method == "resolve_request" }.paramsJson)
            assertEquals("Expected resolve_request threadId", "thr-1", approveParams.getString("threadId"))
            assertEquals("Expected resolve_request requestId", "req-approve-1", approveParams.getString("requestId"))
            assertEquals("Expected resolve_request outcome", "accept", approveParams.getString("outcome"))

            val answerRes = client.answerInboxQuestion("dec-q-2", "Staging")
            assertEquals("Expected answerInboxQuestion to succeed online", CoreActionResult.Accepted, answerRes)
            val questionParams = JSONObject(bridge.sentRpcs.last { it.method == "resolve_request" }.paramsJson)
            assertEquals("Expected question threadId", "thr-2", questionParams.getString("threadId"))
            assertEquals("Expected question requestId", "req-q-2", questionParams.getString("requestId"))
            assertEquals("Expected question outcome", "answered", questionParams.getString("outcome"))
            assertEquals("Expected question answer map", "Staging", questionParams.getJSONObject("answers").getString("env_choice"))
        }

    @Test
    fun finding4d_threadEventBatchUnwrapsItemCompletedAndAppliesRequestResolved() =
        runTest(UnconfinedTestDispatcher()) {
            val (bridge, client) = createPairedConnectedClient(UnconfinedTestDispatcher(testScheduler))
            val threadFlow = client.observeThread("env-demo-mac::thr-1")
            val batchFrame = """
                {
                  "type": "thread_event_batch",
                  "subId": "sub-thr-1",
                  "threadId": "thr-1",
                  "lines": [
                    {"v":1,"seq":1,"at":"2026-12-19T02:48:00Z","type":"thread.created"},
                    {"v":1,"seq":2,"at":"2026-12-19T02:48:01Z","type":"input.accepted","inputId":"in-1","text":"Check git status"},
                    {"v":1,"seq":3,"at":"2026-12-19T02:48:02Z","type":"run.started","runId":"r1"},
                    {"v":1,"seq":4,"at":"2026-12-19T02:48:03Z","type":"item.completed","runId":"r1","item":{"id":"it-1","type":"assistant_message","text":"All clean!","streaming":false}},
                    {"v":1,"seq":5,"at":"2026-12-19T02:48:04Z","type":"request.opened","requestId":"req-inline-1","kind":"approval","summary":"Run tests"},
                    {"v":1,"seq":6,"at":"2026-12-19T02:48:05Z","type":"request.resolved","requestId":"req-inline-1","outcome":"accept"},
                    {"v":1,"seq":7,"at":"2026-12-19T02:48:06Z","type":"run.finished","runId":"r1"}
                  ]
                }
            """.trimIndent()
            bridge.emitInboundFrame("env-demo-mac", "pen-env-demo-mac-1", batchFrame)
            val feedItems = threadFlow.value?.items.orEmpty()
            assertEquals(3, feedItems.size)
            // Feed items are ordered newest-first for Compose LazyColumn(reverseLayout = true) (N13-301).
            assertEquals(ThreadMessageKind.APPROVAL, feedItems[0].kind)
            assertEquals(InlineDecisionState.APPROVED, feedItems[0].approval?.decisionState)
            assertEquals(ThreadMessageKind.ASSISTANT, feedItems[1].kind)
            assertEquals("All clean!", feedItems[1].body)
            assertEquals(ThreadMessageKind.USER, feedItems[2].kind)
            assertEquals("Check git status", feedItems[2].body)
        }

    @Test
    fun finding4e_nonRevokedDisconnectTriggersAutoReconnect() =
        runTest(UnconfinedTestDispatcher()) {
            val (bridge, _) = createPairedConnectedClient(UnconfinedTestDispatcher(testScheduler))
            val opensBefore = bridge.openedManagedSockets.size
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                    environmentId = "env-demo-mac",
                    socketId = "pen-env-demo-mac-1",
                    connected = false,
                    attachmentEpoch = 1L,
                    closeCode = 1006,
                    revision = 2L,
                ),
            )
            advanceTimeBy(3_000L)
            runCurrent()
            assertEquals("Expected auto-reconnect socket open", opensBefore + 1, bridge.openedManagedSockets.size)
        }

    @Test
    fun round2_projectsFrameResolvesUuidProjectAndNullNeedsYouStaysIdle() =
        runTest(UnconfinedTestDispatcher()) {
            val (bridge, client) = createPairedConnectedClient(UnconfinedTestDispatcher(testScheduler))
            assertTrue(
                "Expected subscribe_projects subscription on host connect",
                bridge.sentSubscriptions.any { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROJECTS },
            )
            val cardFrame = """
                {"type":"card_changed","subId":"sc","card":{"id":"thr-uuid","kind":"user","title":"Fix retry","projectId":"c3ef3780-1111-4444-8888-abcdef012345","effectiveCwd":"/tmp/goat-mobile-demo","status":"idle","needsYou":null,"openAsks":0,"updatedAt":"2026-12-19T02:48:30Z"}}
            """.trimIndent()
            bridge.emitInboundFrame("env-demo-mac", "pen-env-demo-mac-1", cardFrame)
            val before = client.workspace.value.threads.first { it.id == "env-demo-mac::thr-uuid" }
            assertFalse("Explicit JSON null needsYou must not set needsAttention", before.needsAttention)
            assertEquals("Fallback from effectiveCwd must avoid raw project UUID", "goat-mobile-demo", before.projectName)

            val projectsFrame = """
                {"type":"projects","subId":"sp","projects":[{"id":"c3ef3780-1111-4444-8888-abcdef012345","title":"goat-mobile-demo-title","workspaceRoot":"/tmp/goat-mobile-demo"}]}
            """.trimIndent()
            bridge.emitInboundFrame("env-demo-mac", "pen-env-demo-mac-1", projectsFrame)
            val after = client.workspace.value.threads.first { it.id == "env-demo-mac::thr-uuid" }
            assertEquals("Projects frame must retroactively update thread projectName", "goat-mobile-demo-title", after.projectName)
        }

    @Test
    fun round2_duplicateApprovalCollapsesToHostRequestIdResolvesAndClearsInbox() =
        runTest(UnconfinedTestDispatcher()) {
            val (bridge, client) = createPairedConnectedClient(UnconfinedTestDispatcher(testScheduler))
            val threadFlow = client.observeThread("env-demo-mac::thr-900")
            val batchFrame = """
                {
                  "type": "thread_event_batch",
                  "subId": "sub-900",
                  "threadId": "thr-900",
                  "lines": [
                    {"v":1,"seq":1,"at":"2026-12-19T02:48:01Z","type":"item.completed","item":{"id":"acp-turn-1:request:permission:1","type":"approval_request","requestId":"permission:1","prompt":"Run git status"}},
                    {"v":1,"seq":2,"at":"2026-12-19T02:48:02Z","type":"request.opened","requestId":"req_host_900","itemId":"acp-turn-1:request:permission:1","kind":"approval","summary":"Run git status","context":"git status"}
                  ]
                }
            """.trimIndent()
            bridge.emitInboundFrame("env-demo-mac", "pen-env-demo-mac-1", batchFrame)
            val approvals = threadFlow.value?.items.orEmpty().filter { it.approval != null }
            assertEquals("item.completed(approval_request) + request.opened must collapse to 1 card", 1, approvals.size)
            assertEquals("Collapsed card must use authoritative host requestId", "req_host_900", approvals[0].approval?.approvalId)

            val res = client.respondToInboxItem("req_host_900", true)
            assertEquals("Expected respondToInboxItem by raw host requestId to succeed", CoreActionResult.Accepted, res)
            val rpcParams = JSONObject(bridge.sentRpcs.last { it.method == "resolve_request" }.paramsJson)
            assertEquals("thr-900", rpcParams.getString("threadId"))
            assertEquals("req_host_900", rpcParams.getString("requestId"))
            assertEquals("accept", rpcParams.getString("outcome"))

            bridge.emitInboundFrame("env-demo-mac", "pen-env-demo-mac-1", """{"type":"inbox","subId":"si","items":[]}""")
            assertTrue("Empty authoritative HostFrame::Inbox must clear inboxItems", client.workspace.value.inboxItems.isEmpty())
        }

    private suspend fun createPairedConnectedClient(
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
    ): Pair<FakeNativeClientBridge, LiveGoatCoreClient> {
        val nowSec = 1_800_000_000L
        val qrLink = buildPenQrV2Link(
            relay = "wss://158-180-76-7.sslip.io",
            directIpv4 = byteArrayOf(100, 64, 1, 22),
            directPort = 47021,
            expiresAtSeconds = nowSec + 300L,
        )
        val bridge = FakeNativeClientBridge()
        bridge.pairPollResponses.addLast(
            PenPairingHttpResponse(
                200,
                """{"deviceId":"dev-emu","environmentId":"env-demo-mac","label":"Demo Mac"}""",
            ),
        )
        bridge.rpcResponder = { true to "{}" }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = null,
            ioDispatcher = dispatcher,
            clockMs = { nowSec * 1000L },
        )
        assertEquals("Expected submitPairingLink Accepted", CoreActionResult.Accepted, client.submitPairingLink(qrLink))
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-demo-mac",
                socketId = "pen-env-demo-mac-1",
                connected = true,
                attachmentEpoch = 1L,
                revision = 1L,
            ),
        )
        assertTrue(
            "Expected client to reach Connected after SOCKET_STATE_CHANGED, got ${client.workspace.value.connectionState}",
            client.workspace.value.connectionState is CoreConnectionState.Connected,
        )
        return bridge to client
    }

    private fun buildPenQrV2Link(
        relay: String,
        directIpv4: ByteArray,
        directPort: Int,
        expiresAtSeconds: Long,
    ): String {
        val out = ByteArrayOutputStream()
        out.write(2)
        out.write(ByteArray(16) { (it + 1).toByte() })
        out.write(ByteArray(32) { (it + 17).toByte() })
        out.write(ByteArray(32) { (it + 49).toByte() })
        out.write(((expiresAtSeconds ushr 24) and 0xFF).toInt())
        out.write(((expiresAtSeconds ushr 16) and 0xFF).toInt())
        out.write(((expiresAtSeconds ushr 8) and 0xFF).toInt())
        out.write((expiresAtSeconds and 0xFF).toInt())
        out.write(1)
        val relayBytes = relay.toByteArray(StandardCharsets.US_ASCII)
        out.write(relayBytes.size)
        out.write(relayBytes)
        out.write(1)
        out.write(4)
        out.write(directIpv4)
        out.write((directPort ushr 8) and 0xFF)
        out.write(directPort and 0xFF)
        val encoded = PairingLinkParser.encodeBase64Url(out.toByteArray())
        return "goat2-native-dev://pair?pen=$encoded"
    }
}
