package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.ffi.NativeActivityItemRecord
import si.goat.mobile.core.transport.PairingLinkParser
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.pairing.pairing.ConnectionPhase
import si.goat.mobile.features.pairing.pairing.PenIdentityOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute
import java.io.ByteArrayOutputStream
import java.nio.charset.StandardCharsets
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.MainActivity

/**
 * Round-4 regression suite for Android `#6558`:
 * 1. JNI detach abort prevention (`UniFFIPenSocketProxy` dispatches strictly off the JNA/Tokio thread in FIFO order).
 * 2. A5 (`#6611`) `LivePairingHost` confirm card inspection (`inspectPenInvite`), 6-digit `PenPairingView.Code`
 *    streaming, `Paired` outcome, and `awaitPenIdentity()` completion on `phone_hello`.
 * 3. `MainActivity.normalizeNativeDeepLinkUrl` -> `GoatDeepLink.parse` routing `goat2-native-dev://pair?pen=...`
 *    into `GoatRoute.Pair` (A5 confirm card UI).
 * 4. Parity regressions: `usage_limit` dropped from Inbox, non-`needs_you` activities dropped from orange-dot count,
 *    `coveredUserInputIds` prompt dedup + `input.changed(cancelled)` / `input.delivered(refused)` suppression +
 *    `request.resolved` settling `InlineAskPayload.selectedAnswer`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class M3IntAndroidRound4FixesTest {

    interface SimulatedPenSocketListener {
        fun onOpen(socketId: String, generation: Long, path: String)
        fun onTextFrame(socketId: String, generation: Long, text: String)
        fun onBinaryFrame(socketId: String, generation: Long, data: ByteArray)
        fun onClose(event: SimulatedCloseEvent)
    }

    data class SimulatedCloseEvent(
        val socketId: String,
        val code: Int,
        val reason: String,
        val clean: Boolean,
        val refusalReason: String?,
        val error: String?,
    )

    private fun buildSamplePenQrV2Base64Url(): String {
        val out = ByteArrayOutputStream()
        out.write(2)
        out.write(ByteArray(16) { 0x41 })
        out.write(ByteArray(32) { 0x42 })
        out.write(ByteArray(32) { 0x43 })
        val expiresAt = (System.currentTimeMillis() / 1000L) + 600L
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
        out.write(byteArrayOf(100, 64, 1, 9))
        out.write((47021 ushr 8) and 0xFF)
        out.write(47021 and 0xFF)
        return PairingLinkParser.encodeBase64Url(out.toByteArray())
    }

    @Test
    fun uniFfiPenSocketProxyDispatchesStrictlyOffJnaThreadInFifoOrder() {
        val executor = Executors.newSingleThreadExecutor { r -> Thread(r, "goat-pen-test-dispatch") }
        try {
            val events = CopyOnWriteArrayList<String>()
            val threads = CopyOnWriteArrayList<String>()
            val closeLatch = CountDownLatch(1)
            val pongLatch = CountDownLatch(1)
            val syncDuringCallback = AtomicBoolean(false)

            val dispatcher = UniFFIPenSocketProxy.Dispatcher(
                environmentId = "env-mac",
                callbackExecutor = executor,
                onAttach = { socketId, _ ->
                    threads.add(Thread.currentThread().name)
                    events.add("attach:$socketId")
                    7L
                },
                onIngest = { socketId, epoch, text, _ ->
                    threads.add(Thread.currentThread().name)
                    events.add("ingest:$socketId:$epoch:$text")
                },
                onSendRaw = { socketId, payload ->
                    threads.add(Thread.currentThread().name)
                    events.add("send:$socketId:$payload")
                    if ("pong" in payload) pongLatch.countDown()
                },
                onClosed = { socketId, epoch, code, reason, _, _ ->
                    threads.add(Thread.currentThread().name)
                    events.add("close:$socketId:$epoch:$code:$reason")
                    closeLatch.countDown()
                },
                onInboundFrame = { socketId, text ->
                    threads.add(Thread.currentThread().name)
                    events.add("inbound:$socketId:$text")
                },
            )
            val proxy = object : SimulatedPenSocketListener {
                override fun onOpen(socketId: String, generation: Long, path: String) =
                    dispatcher.onOpen(socketId, path)
                override fun onTextFrame(socketId: String, generation: Long, text: String) =
                    dispatcher.onTextFrame(socketId, text)
                override fun onBinaryFrame(socketId: String, generation: Long, data: ByteArray) =
                    dispatcher.onBinaryFrame(socketId, data)
                override fun onClose(event: SimulatedCloseEvent) =
                    dispatcher.onClose(event.socketId, event.code, event.reason, event.clean, event.refusalReason, event.error)
            }

            val jnaDone = CountDownLatch(1)
            val simulatedTokioThread = Thread({
                proxy.onOpen("sock-1", 1L, "/ws")
                proxy.onTextFrame("sock-1", 1L, """{"type":"ping","at":"2026-12-19T00:00:00Z"}""")
                proxy.onBinaryFrame("sock-1", 1L, """{"type":"cards_caught_up"}""".toByteArray(StandardCharsets.UTF_8))
                // The pong must be on its way before the close, or the close can overtake it.
                pongLatch.await(5, TimeUnit.SECONDS)
                proxy.onClose(SimulatedCloseEvent("sock-1", 1000, "done", true, null, null))
                if (threads.any { it == "rust-tokio-sim" }) syncDuringCallback.set(true)
                jnaDone.countDown()
            }, "rust-tokio-sim")
            simulatedTokioThread.start()

            assertTrue("Simulated Tokio callback thread must return promptly", jnaDone.await(5, TimeUnit.SECONDS))
            assertTrue("Ordered JVM executor must finish all 4 callbacks", closeLatch.await(5, TimeUnit.SECONDS))
            assertFalse("No Rust/JNA callback may execute synchronously on the Tokio thread", syncDuringCallback.get())
            assertTrue(
                "All callbacks must execute on goat-pen-test-dispatch, got: $threads",
                threads.isNotEmpty() && threads.all { it == "goat-pen-test-dispatch" },
            )
            assertEquals("attach:sock-1", events.first())
            assertTrue("Text ping frame must send pong with epoch 7", events.any { it.startsWith("send:sock-1:") && it.contains("\"pong\"") })
            assertTrue("Text frame must ingest with epoch 7 set by onOpen", events.any { it.startsWith("ingest:sock-1:7:") && it.contains("\"ping\"") })
            assertEquals("close:sock-1:7:1000:done", events.last())
        } finally {
            executor.shutdownNow()
        }
    }

    @Test
    fun livePairingHostInspectsStreamsSixDigitCodeAndCompletesIdentityOnPhoneHello() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.pairPollResponses.addAll(
            listOf(
                PenPairingHttpResponse(202, "{}"),
                PenPairingHttpResponse(204, ""),
                PenPairingHttpResponse(
                    200,
                    """{"deviceId":"dev-android-1","environmentId":"env-demo-mac","label":"Demo Mac"}""",
                ),
            ),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = null,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_112_510_000L },
        )

        val qrLink = "goat2-dev://pair?pen=${buildSamplePenQrV2Base64Url()}"
        val inspected = client.pairingHost.inspectPenInvite(qrLink)
        assertEquals("100.64.1.9:47021", inspected)

        val views = mutableListOf<PenPairingView>()
        val outcome = client.pairingHost.runPenPairing(PenPairingRequest.Payload(qrLink)) { views.add(it) }
        runCurrent()

        assertTrue("Expected Finished(Paired) outcome, got $outcome", outcome is PenPairingOutcome.Finished && outcome.view is PenPairingView.Paired)
        assertTrue("Expected Dialling view in $views", views.any { it is PenPairingView.Dialling })
        assertTrue("Expected Requesting view in $views", views.any { it is PenPairingView.Requesting })
        assertTrue("Expected 6-digit Code view in $views", views.any { it is PenPairingView.Code && it.code == "482910" })
        assertTrue("Expected Paired view in $views", views.any { it is PenPairingView.Paired })

        val openedSock = bridge.openedManagedSockets.first().second
        var identityOutcome: PenIdentityOutcome? = null
        val waitJob = launch { identityOutcome = client.pairingHost.awaitPenIdentity() }
        bridge.emitInboundFrame(
            environmentId = "env-demo-mac",
            socketId = openedSock.socketId,
            rawJson = """{"type":"phone_hello","environmentId":"env-demo-mac","label":"Demo Mac"}""",
        )
        advanceTimeBy(150L)
        runCurrent()
        waitJob.join()

        assertEquals(PenIdentityOutcome.COMPLETED, identityOutcome)
        val rememberResult = client.pairingHost.rememberHub(ConnectHubIntent.HUB, "env-demo-mac")
        assertEquals(CoreActionResult.Accepted, rememberResult)

        val connSnap = client.pairingHost.connections.value
        assertTrue("LivePairingHost connections must report attached=true", connSnap.attached)
        assertTrue("LivePairingHost connections must report loaded=true", connSnap.loaded)
        assertEquals(1, connSnap.environments.size)
        assertEquals(ConnectionPhase.CONNECTED, connSnap.environments[0].phase)
    }

    @Test
    fun cutoverGatedInspectPenInviteSuspendsWhileRunningAndReturnsAddressOnceSettled() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val cutoverFlow = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Running)
        val bridge = FakeNativeClientBridge()
        var underlyingCreated = 0
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = cutoverFlow,
            underlyingProvider = {
                underlyingCreated += 1
                LiveGoatCoreClient(
                    penChannel = PenChannel.DEV,
                    bridge = bridge,
                    secretStore = null,
                    ioDispatcher = dispatcher,
                    clockMs = { 1_766_112_510_000L },
                )
            },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        val qrLink = "goat2-dev://pair?pen=${buildSamplePenQrV2Base64Url()}"
        var inspected: String? = null
        val job = launch { inspected = gated.pairingHost.inspectPenInvite(qrLink) }
        runCurrent()
        assertEquals("Underlying client must not be instantiated while cutover is Running", 0, underlyingCreated)

        cutoverFlow.value = CutoverMigrationState.NoLegacyData
        runCurrent()
        job.join()
        assertEquals("100.64.1.9:47021", inspected)
    }

    @Test
    fun mainActivityNormalizesNativeDevSchemeIntoGoatRoutePair() {
        val raw = "goat2-native-dev://pair?pen=TEST_PAYLOAD_123"
        val normalized = MainActivity.normalizeNativeDeepLinkUrl(raw)
        assertEquals("goat2-dev://pair?pen=TEST_PAYLOAD_123", normalized)
        val parsed = GoatDeepLink.parse(normalized)
        assertNotNull("Expected GoatDeepLink.parse to match normalized pair link", parsed)
        val route = (parsed as GoatDeepLink.Route).route as GoatRoute.Pair
        assertEquals("TEST_PAYLOAD_123", route.params["pen"])
    }

    @Test
    fun parityUsageLimitDroppedOrangeDotCleanAndThreadPageDedupAndQuestionResolved() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = null,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_112_510_000L },
        )

        // Orange dot regression: running/unread_done activity records never project into Inbox.
        val projectedActivity = LiveGoatCoreClientProjections.projectActivityItems(
            records = listOf(
                NativeActivityItemRecord(
                    environmentId = "env-1",
                    itemId = "thr-run",
                    title = "Running",
                    bucket = InboxBucket.RUNNING,
                    kind = InboxItemKind.APPROVAL,
                    requiresAction = false,
                    isUnread = false,
                    lastActivityAtMs = 1L,
                ),
                NativeActivityItemRecord(
                    environmentId = "env-1",
                    itemId = "thr-done",
                    title = "Done",
                    bucket = InboxBucket.UNREAD_DONE,
                    kind = InboxItemKind.APPROVAL,
                    requiresAction = false,
                    isUnread = true,
                    lastActivityAtMs = 2L,
                ),
            ),
            hostsById = emptyMap(),
        )
        assertTrue("Running and unread_done activities must not produce Inbox items", projectedActivity.isEmpty())

        // JSON null trap regression: `"archivedAt": null`, `"pinnedAt": null`, `"activeRunId": null`, `"projectId": null`
        // must NOT turn into `"null"` strings on Android org.json.JSONObject.
        bridge.emitInboundFrame(
            environmentId = "env-1",
            socketId = "sock-1",
            rawJson = """{"type":"card_changed","subId":"sc-1","card":{
              "id":"thr-active-nulls","kind":"user","title":"Active Thread","status":"idle",
              "projectId":null,"activeRunId":null,"pinnedAt":null,"archivedAt":null,
              "lastActivityAt":null,"updatedAt":"2026-12-19T02:00:00Z","needsYou":null
            }}""",
        )
        runCurrent()
        val card = client.workspace.value.threads.firstOrNull { it.id == "env-1::thr-active-nulls" }
        assertNotNull("Active thread card with JSON null fields must project into threads", card)
        assertFalse("archivedAt: null must NOT mark thread as archived", card!!.isArchived)
        assertFalse("pinnedAt: null must NOT mark thread as pinned", card.isPinned)
        assertFalse("activeRunId: null must NOT mark thread as running", card.isRunning)
        assertEquals("projectId: null must NOT project literal 'null'", "", card.projectName)

        // usage_limit dropped from authoritative Inbox frame.
        bridge.emitInboundFrame(
            environmentId = "env-1",
            socketId = "sock-1",
            rawJson = """{"type":"inbox","subId":"s1","items":[
              {"id":"ul-1","source":"pending_request","kind":"usage_limit","title":"Limit","status":"open","pending":{"threadId":"t1","requestId":"r-ul"}},
              {"id":"ap-1","source":"pending_request","kind":"approval","title":"Run tests","status":"open","pending":{"threadId":"t1","requestId":"r-ap","approval":{"kind":"command","prompt":"./gradlew test"}}}
            ]}""",
        )
        runCurrent()
        assertEquals(listOf("ap-1"), client.workspace.value.inboxItems.map { it.id })

        // coveredUserInputIds dedup + input.changed(cancelled) + input.delivered(refused) + request.resolved ask answer.
        val pageJson = """{"lines":[
          {"v":1,"seq":1,"at":"2026-12-19T02:00:00Z","type":"input.accepted","inputId":"in-1","text":"Echoed prompt"},
          {"v":1,"seq":2,"at":"2026-12-19T02:00:01Z","type":"item.completed","runId":"r1","item":{"id":"u-99","messageId":"in-1","type":"user_message","text":"Echoed prompt"}},
          {"v":1,"seq":3,"at":"2026-12-19T02:00:02Z","type":"input.accepted","inputId":"in-2","text":"Unechoed prompt"},
          {"v":1,"seq":4,"at":"2026-12-19T02:00:03Z","type":"input.accepted","inputId":"in-3","text":"Cancelled prompt"},
          {"v":1,"seq":5,"at":"2026-12-19T02:00:03Z","type":"input.changed","inputId":"in-3","cancelled":true},
          {"v":1,"seq":6,"at":"2026-12-19T02:00:04Z","type":"input.accepted","inputId":"in-4","text":"Refused prompt"},
          {"v":1,"seq":7,"at":"2026-12-19T02:00:04Z","type":"input.delivered","inputId":"in-4","outcome":"refused"},
          {"v":1,"seq":8,"at":"2026-12-19T02:00:05Z","type":"item.completed","runId":"r1","item":{"id":"q-1","type":"user_input_request","requestId":"req-q-1","questions":[{"id":"layout","question":"Layout?","options":[{"label":"Compact"}]}]}},
          {"v":1,"seq":9,"at":"2026-12-19T02:00:06Z","type":"request.resolved","requestId":"req-q-1","outcome":"answered","answers":{"layout":"Compact"}}
        ]}"""
        val parsed = LiveGoatCoreClientProjections.parseThreadPage(pageJson)
        val userItems = parsed.items.filter { it.kind == ThreadMessageKind.USER }
        // parseThreadPage returns newest-first for Compose LazyColumn(reverseLayout = true) (N13-301).
        assertEquals(listOf("Unechoed prompt", "Echoed prompt"), userItems.map { it.body })
        assertEquals("in-1", userItems[1].id)
        val askItem = parsed.items.firstOrNull { it.ask?.askId == "req-q-1" }
        assertNotNull("Expected ask item in parsed thread page", askItem)
        assertEquals("Compact", askItem?.ask?.selectedAnswer)
    }
}
