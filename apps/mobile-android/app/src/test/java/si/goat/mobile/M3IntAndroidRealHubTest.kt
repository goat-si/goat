package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.NativeActivityItemRecord
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeClientSurface
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.ffi.NativeShellCardRecord
import si.goat.mobile.core.transport.PairingLinkParser
import si.goat.mobile.core.transport.PairingParseResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.ParsedPairingPayload
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.features.devtools.PrFilter
import si.goat.mobile.core.storage.CatalogSchemaValidator
import si.goat.mobile.core.storage.SecureSecretStore
import java.io.ByteArrayOutputStream
import java.nio.charset.StandardCharsets
import si.goat.mobile.app.CutoverMigrationState

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class M3IntAndroidRealHubTest {

    @Test
    fun path1_penQrV2DecodeAndRealHubPairingOpensManagedSocket() = runTest(UnconfinedTestDispatcher()) {
        val nowSec = 1_800_000_000L
        val qrLink = buildPenQrV2Link(
            relay = "wss://158-180-76-7.sslip.io",
            directIpv4 = byteArrayOf(100, 64, 1, 22),
            directPort = 47021,
            expiresAtSeconds = nowSec + 300L,
        )

        val parsed = PairingLinkParser.parse(qrLink, PenChannel.DEFAULT_RELEASE_RELAYS, nowSec)
        assertTrue(parsed is PairingParseResult.Valid)
        val qrPayload = (parsed as PairingParseResult.Valid).payload as ParsedPairingPayload.PenQr
        assertEquals(2, qrPayload.qr.version)
        assertEquals(listOf("100.64.1.22:47021"), qrPayload.qr.direct)

        // Empty compiled relay allowlist MUST fail closed.
        assertTrue(PairingLinkParser.parse(qrLink, emptyList(), nowSec) is PairingParseResult.Invalid)
        // Scheme smuggling, credential smuggling, and non-IPv6 `fd*` domains MUST be rejected.
        assertTrue(PairingLinkParser.parse("goat2://pair?url=file:///etc/passwd") is PairingParseResult.Invalid)
        assertTrue(PairingLinkParser.parse("goat2://pair?url=javascript:alert(1)") is PairingParseResult.Invalid)
        assertTrue(PairingLinkParser.parse("https://user:pass@example.com#token=abc") is PairingParseResult.Invalid)
        assertTrue(PairingLinkParser.parse("http://8.8.8.8#token=abc") is PairingParseResult.Invalid)
        assertTrue(PairingLinkParser.parse("http://fd-evil.com#token=abc") is PairingParseResult.Invalid)

        val bridge = FakeNativeClientBridge()
        bridge.pairPollResponses.addLast(PenPairingHttpResponse(202, "{}"))
        bridge.pairPollResponses.addLast(
            PenPairingHttpResponse(
                200,
                """{"deviceId":"dev-pixel","environmentId":"env-mbp-hub","label":"MacBook Pro Hub"}""",
            ),
        )
        val secretStore = InMemorySecretStore()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = secretStore,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { nowSec * 1000L },
        )

        val result = client.submitPairingLink(qrLink)
        assertEquals(CoreActionResult.Accepted, result)
        assertTrue(client.pairingState.value is PairingState.Paired)
        assertEquals(1, bridge.openedManagedSockets.size)
        val (envId, opts) = bridge.openedManagedSockets.first()
        assertEquals("env-mbp-hub", envId)
        assertEquals("goat2", opts.service)
        assertEquals("/ws", opts.wsPath)
        assertEquals("", opts.localSignKeyB64)
        assertEquals(listOf("100.64.1.22:47021"), opts.direct)
        assertTrue(secretStore.contains("goat.native.paired-hosts.v1"))
    }

    @Test
    fun path2And3_hotShellThreadsInboxAndReconnectThreadSubscriptionWorkEndToEnd() =
        runTest(UnconfinedTestDispatcher()) {
            val bridge = FakeNativeClientBridge()
            bridge.shellCards.add(
                NativeShellCardRecord(
                    environmentId = "env-mbp",
                    threadId = "thr-100",
                    title = "Real Hub E2E Thread",
                    subtitle = "Ready for input",
                    projectId = "goat",
                    status = "ready",
                    owned = true,
                    unreadCount = 2,
                    sortTsMs = 1_750_000_000_000L,
                ),
            )
            bridge.activityItems.add(
                NativeActivityItemRecord(
                    environmentId = "env-mbp",
                    itemId = "thr-100",
                    title = "Approval needed",
                    bucket = InboxBucket.NEEDS_YOU,
                    kind = InboxItemKind.APPROVAL,
                    requiresAction = true,
                    isUnread = true,
                    lastActivityAtMs = 1_750_000_000_000L,
                ),
            )
            bridge.rpcResponder = { req ->
                when (req.method) {
                    "read_page" -> true to """{"lines":[{"v":1,"seq":7,"at":"2026-12-19T00:00:00Z","type":"input.accepted","text":"Hello MacBook Pro"}]}"""
                    else -> true to "{}"
                }
            }

            val client = LiveGoatCoreClient(
                penChannel = PenChannel.RELEASE,
                bridge = bridge,
                ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            )

            // Hot-shell paint populates BOTH threads AND inboxItems immediately.
            assertEquals(1, client.workspace.value.threads.size)
            assertEquals("env-mbp::thr-100", client.workspace.value.threads.first().id)
            assertEquals(1, client.workspace.value.inboxItems.size)
            assertEquals(1, client.workspace.value.needsYouCount)

            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                    environmentId = "env-mbp",
                    socketId = "sock-1",
                    connected = true,
                    attachmentEpoch = 1L,
                    revision = 1L,
                ),
            )
            assertTrue(client.workspace.value.connectionState is CoreConnectionState.Connected)
            bridge.emitInboundFrame("env-mbp", "sock-1", """{"type":"phone_hello","environmentId":"env-mbp","hello":{"capabilities":[]}}""")
            val topics = bridge.sentSubscriptions.map { it.topic }.toSet()
            assertTrue("subscribe_cards" in topics)
            assertTrue("subscribe_inbox" in topics)
            assertTrue("subscribe_fleet" in topics)
            assertTrue("subscribe_host_status" in topics)
            assertTrue(bridge.sentRpcs.none { it.method == "list_bots" })
            bridge.emitInboundFrame("env-mbp", "sock-1", """{"type":"bot_changed","subId":"cards","bot":{"botId":"bot-1","role":"main","sessionThreadId":"thr-100","name":"Architect","defaultModelSelection":{"instanceId":"codex","model":"test-model"}}}""")
            bridge.emitInboundFrame("env-mbp", "sock-1", """{"type":"cards_caught_up","subId":"cards"}""")
            assertEquals(1, client.workspace.value.bots.size)

            // Path 3: observeThread sends subscribe_thread + read_page (with required `before`) & parses `lines`.
            val threadFlow = client.observeThread("env-mbp::thr-100")
            val deltaFlow = client.observeStreamingDelta("env-mbp::thr-100")
            assertTrue(bridge.activeSurfaces.any { it == NativeClientSurface.Thread("env-mbp", "thr-100") })
            val readPageRpc = bridge.sentRpcs.first { it.method == "read_page" }
            val readPageParams = JSONObject(readPageRpc.paramsJson)
            assertTrue(readPageParams.has("before"))
            assertEquals(1, threadFlow.value?.items?.size)
            assertEquals("Hello MacBook Pro", threadFlow.value?.items?.first()?.body)

            // Disconnect and reconnect MUST re-subscribe already-observed threads.
            val subCountBefore = bridge.sentSubscriptions.count { it.topic == "subscribe_thread" }
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                    environmentId = "env-mbp",
                    socketId = "sock-1",
                    connected = false,
                    attachmentEpoch = 1L,
                    closeCode = 1006,
                    revision = 2L,
                ),
            )
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                    environmentId = "env-mbp",
                    socketId = "sock-2",
                    connected = true,
                    attachmentEpoch = 2L,
                    revision = 3L,
                ),
            )
            val subCountAfter = bridge.sentSubscriptions.count { it.topic == "subscribe_thread" }
            assertEquals(subCountBefore + 1, subCountAfter)

            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                    environmentId = "env-mbp",
                    threadId = "thr-100",
                    itemId = "m2",
                    text = "Streaming ",
                    isFinal = false,
                    revision = 4L,
                ),
            )
            assertEquals("Streaming ", deltaFlow.value)
            bridge.activeMarkdown = "Streaming complete!"
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                    environmentId = "env-mbp",
                    threadId = "thr-100",
                    itemId = "m2",
                    text = "complete!",
                    isFinal = true,
                    revision = 5L,
                ),
            )
            assertEquals("", deltaFlow.value)
            assertEquals("Streaming complete!", threadFlow.value?.items?.firstOrNull()?.body)
        }

    @Test
    fun path4And5_canonicalWireContractsOutboxAndM4ADevSurfacesMatchSchema() =
        runTest(UnconfinedTestDispatcher()) {
            val bridge = FakeNativeClientBridge()
            bridge.rpcResponder = { true to "{}" }
            val fixedClockMs = 1_800_000_000_000L
            val client = LiveGoatCoreClient(
                penChannel = PenChannel.RELEASE,
                bridge = bridge,
                ioDispatcher = UnconfinedTestDispatcher(testScheduler),
                clockMs = { fixedClockMs },
            )

            // Offline approval enqueues as OFFLINE_APPROVAL (not THREAD_MESSAGE).
            val queuedApproval = client.respondToInlineApproval("env-mbp::thr-100", "req-offline", true)
            assertTrue(queuedApproval is CoreActionResult.QueuedOffline)
            assertEquals(NativeOutboxKind.OFFLINE_APPROVAL, bridge.outbox.first().kind)

            // Path 4 offline send queues as THREAD_MESSAGE with valid InputMode ("followup").
            val queuedMsg = client.sendMessage("env-mbp::thr-100", "Ship native Android")
            assertTrue(queuedMsg is CoreActionResult.QueuedOffline)
            assertEquals(2, bridge.outbox.size)

            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                    environmentId = "env-mbp",
                    socketId = "sock-2",
                    connected = true,
                    attachmentEpoch = 2L,
                    revision = 1L,
                ),
            )
            val sendRpc = bridge.sentRpcs.first { it.method == "send_input" }
            val sendParams = JSONObject(sendRpc.paramsJson)
            assertEquals("followup", sendParams.getString("mode"))
            assertFalse(sendParams.has("attachments"))
            assertTrue(!sendRpc.clientRequestId.isNullOrBlank())

            // Path 5: resolve_request (`outcome`), snooze_thread (`snoozedUntil`), mark_read (`seq`), cancel_queued (`inputId`).
            assertEquals(CoreActionResult.Accepted, client.respondToInlineApproval("env-mbp::thr-100", "req-9", true))
            assertEquals(CoreActionResult.Accepted, client.answerInlineAsk("env-mbp::thr-100", "ask-2", "Yes"))
            assertEquals(CoreActionResult.Accepted, client.snoozeInboxItem("thr-100", "1h"))
            assertEquals(CoreActionResult.Accepted, client.markInboxItemRead("thr-100"))
            assertEquals(CoreActionResult.Accepted, client.cancelOutboxItem("env-mbp::thr-100", "inp-42"))
            assertEquals(CoreActionResult.Accepted, client.createThread(null, "bot-1").first)

            val resolveParams = JSONObject(bridge.sentRpcs.last { it.method == "resolve_request" }.paramsJson)
            assertEquals("answered", resolveParams.getString("outcome"))
            assertEquals("Yes", resolveParams.getString("text"))

            val snoozeParams = JSONObject(bridge.sentRpcs.first { it.method == "snooze_thread" }.paramsJson)
            assertTrue(snoozeParams.getString("snoozedUntil").endsWith("Z"))
            assertFalse(snoozeParams.has("duration"))

            val markReadParams = JSONObject(bridge.sentRpcs.first { it.method == "mark_read" }.paramsJson)
            assertTrue(markReadParams.getLong("seq") >= 1L)

            val cancelParams = JSONObject(bridge.sentRpcs.first { it.method == "cancel_queued" }.paramsJson)
            assertEquals("inp-42", cancelParams.getString("inputId"))

            val startParams = JSONObject(bridge.sentRpcs.first { it.method == "start_thread" }.paramsJson)
            assertEquals("bot", startParams.getString("kind"))
            assertEquals("bot-1", startParams.getString("botId"))
            assertFalse(startParams.has("text"))
            assertEquals(CoreActionResult.Accepted, client.createThread("Run tests", null).first)
            val userParams = JSONObject(bridge.sentRpcs.last { it.method == "start_thread" }.paramsJson)
            assertEquals("user", userParams.getString("kind"))
            assertEquals("Run tests", userParams.getString("title"))

            // M4-A Dev Surfaces: canonical tags + closed-schema fields + fire-and-forget terminal_input.
            assertTrue(client.loadDiffSnapshot("env-mbp::thr-100", DiffScope.WORKING_TREE) is CoreValueResult.Success)
            assertTrue(client.loadFilesSnapshot("env-mbp::thr-100", ".") is CoreValueResult.Success)
            assertTrue(client.loadTerminalSnapshot("env-mbp::thr-100") is CoreValueResult.Success)
            assertTrue(client.sendTerminalInput("term-1", "ls\n") is CoreValueResult.Success)
            assertTrue(client.loadPullRequests(PrFilter()) is CoreValueResult.Success)

            val diffParams = JSONObject(bridge.sentRpcs.first { it.method == "vcs_diff" }.paramsJson)
            assertEquals("uncommitted", diffParams.getString("scope"))
            assertTrue(bridge.sentRawTextFrames.any { it.second.contains("\"terminal_input\"") })

            // Strict host isolation & lifecycle surface preservation.
            assertTrue(client.loadDiffSnapshot("env-other::thr-9", DiffScope.WORKING_TREE) is CoreValueResult.Failure)
            client.observeThread("env-mbp::thr-100")
            client.didEnterBackground()
            client.didBecomeActive()
            assertEquals(NativeClientSurface.Thread("env-mbp", "thr-100"), bridge.activeSurfaces.last())
            assertEquals(1, bridge.quiesceCount)
            assertEquals(1, bridge.resumeCount)
        }

    @Test
    fun cutoverGateAndCatalogSchemaValidatorFailClosed() = runTest(UnconfinedTestDispatcher()) {
        val cutoverFlow = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Running)
        var providerInvocations = 0
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            cutoverState = cutoverFlow,
            underlyingProvider = {
                providerInvocations += 1
                LiveGoatCoreClient(
                    penChannel = PenChannel.RELEASE,
                    bridge = FakeNativeClientBridge(),
                    ioDispatcher = dispatcher,
                )
            },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )

        assertTrue(gated.refreshWorkspace() is CoreActionResult.Unavailable)
        assertEquals(0, providerInvocations)

        cutoverFlow.value = CutoverMigrationState.NoLegacyData
        assertEquals(1, providerInvocations)

        assertTrue(
            CatalogSchemaValidator.validate(
                "goat.connection-catalog.v1",
                """{"schemaVersion":1,"targets":[],"profiles":[]}""",
            ) is CatalogSchemaValidator.ValidationResult.Valid,
        )
        assertTrue(
            CatalogSchemaValidator.validate(
                "goat.connection-catalog.v1",
                """{"schemaVersion":99}""",
            ) is CatalogSchemaValidator.ValidationResult.Invalid,
        )
        assertEquals("env-a::thr-1", HostScopedThreadId.format("env-a", "thr-1"))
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
        return "goat2://pair?pen=$encoded"
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val map = LinkedHashMap<String, String>()
        override fun contains(key: String): Boolean = map.containsKey(key)
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
    }
}
