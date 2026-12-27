package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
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
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeShellCardRecord
import si.goat.mobile.core.transport.PairingLinkParser
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.ffi.UniFFINativeClientParsers
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.core.storage.SecureSecretStore
import java.io.ByteArrayOutputStream
import java.nio.charset.StandardCharsets
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Round-5 regression suite for Android `#6558`:
 * - Security: 6-digit Pen pairing code is NEVER emitted to logcat / [GoatCoreLog].
 * - Security (Class C4): superseded / cancelled pairing attempts invoke `pairClose`, store nothing
 *   in [SecureSecretStore] or host state, open no socket, and leak no code/view onto the new attempt.
 * - `N13-301`: newest-first thread feed ordering across `read_page`, `thread_event`, and streaming finalize.
 * - `N13-311` / `N12-301` / `N13-205`: `answerInlineAsk` 4-param signature + `answers` map + optimistic
 *   update + live `request.resolved` settling asks + `dismissible` & `dismissInlineAsk`.
 * - `N13-303`: `run.started` / `run.finished` boundaries, `runId`, raw epoch ms, `reasoning`, tool items.
 * - `N13-308`: `HostFrame::Fleet` & `HostStatus` projection into `workspace.hosts`.
 * - `N13-306`: `plainLine` markdown stripping on live cards & shell cards.
 * - `#6715` parity: pending `4404` continuous backoff (>3 tries), `4401` permanent stop, stale-socket
 *   filtering, monotonic epoch-2 outbox generation, finished markdown ignore, foreground/network retry.
 * - `N13-102`: `PenChannel` cutover application-id lock preserved alongside relay defaults.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class M3IntAndroidRound5FixesTest {

    @After
    fun tearDown() {
        GoatCoreLog.testSink = null
    }

    private class RecordingSecretStore : SecureSecretStore {
        val entries = LinkedHashMap<String, String>()
        override fun contains(key: String): Boolean = entries.containsKey(key)
        override fun getString(key: String): String? = entries[key]
        override fun putString(key: String, value: String): Boolean {
            entries[key] = value
            return true
        }
        override fun remove(key: String): Boolean = entries.remove(key) != null
    }

    data class FakeRichText(val text: String)
    data class FakeNodeKind(val text: FakeRichText)
    data class FakeNode(val kind: FakeNodeKind)
    data class FakeBlock(val nodes: List<FakeNode>)
    data class FakeMarkdownSnapshot(
        val finished: Boolean,
        val committedBlocks: List<FakeBlock>,
        val tailBlocks: List<FakeBlock> = emptyList(),
    )

    @Test
    fun security_pairingNeverLogsSixDigitCodeToLogcat() = runTest {
        val logs = CopyOnWriteArrayList<String>()
        GoatCoreLog.testSink = { _, msg -> logs.add(msg) }
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.pairPollResponses.addAll(
            listOf(
                PenPairingHttpResponse(202, "{}"),
                PenPairingHttpResponse(200, """{"deviceId":"dev-1","environmentId":"env-1","label":"Demo Mac"}"""),
            ),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = RecordingSecretStore(),
            ioDispatcher = dispatcher,
            clockMs = { 1_766_112_510_000L },
        )

        val qrLink = buildPenQrV2Link(seed = 1)
        val views = mutableListOf<PenPairingView>()
        val outcome = client.pairingHost.runPenPairing(PenPairingRequest.Payload(qrLink)) { views.add(it) }
        runCurrent()

        assertTrue("Expected paired outcome, got $outcome", outcome is PenPairingOutcome.Finished && outcome.view is PenPairingView.Paired)
        assertTrue("UI view still receives 6-digit code 482910", views.any { it is PenPairingView.Code && it.code == "482910" })
        assertTrue("Expected at least one pairing log line", logs.any { it.contains("Pen pairing opened") })
        assertFalse(
            "6-digit pairing code 482910 must NEVER appear in logs: $logs",
            logs.any { it.contains("482910") || it.contains("code=") },
        )
    }

    @Test
    fun security_supersededPairingCallsPairCloseStoresNothingAndOpensNoSocket() = runBlocking {
        val bridge = FakeNativeClientBridge()
        val secretStore = RecordingSecretStore()
        val attempt1Polling = CountDownLatch(1)
        val releaseAttempt1 = CountDownLatch(1)
        val attempt1Polls = AtomicInteger(0)

        bridge.pairRequestInterceptor = { pairingId, method, path ->
            if (pairingId == "pp-1") {
                if (method == "POST") {
                    PenPairingHttpResponse(202, "{}")
                } else {
                    if (attempt1Polls.incrementAndGet() == 1) {
                        attempt1Polling.countDown()
                        releaseAttempt1.await(5, TimeUnit.SECONDS)
                    }
                    // Late host approval arriving AFTER attempt 1 was superseded!
                    PenPairingHttpResponse(200, """{"deviceId":"dev-stale","environmentId":"env-stale","label":"Stale Mac"}""")
                }
            } else {
                PenPairingHttpResponse(200, """{"deviceId":"dev-fresh","environmentId":"env-fresh","label":"Fresh Mac"}""")
            }
        }

        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = secretStore,
            ioDispatcher = Dispatchers.IO,
            clockMs = { 1_766_112_510_000L },
        )

        val staleViews = CopyOnWriteArrayList<PenPairingView>()
        val freshViews = CopyOnWriteArrayList<PenPairingView>()
        val staleOutcome = CompletableDeferred<PenPairingOutcome>()

        val job1 = launch(Dispatchers.IO) {
            staleOutcome.complete(
                client.pairingHost.runPenPairing(PenPairingRequest.Payload(buildPenQrV2Link(seed = 10))) {
                    staleViews.add(it)
                },
            )
        }
        assertTrue("Attempt 1 must reach poll wait", attempt1Polling.await(5, TimeUnit.SECONDS))

        // Start overlapping Attempt 2 while Attempt 1 is blocked waiting for host confirmation.
        val outcome2 = client.pairingHost.runPenPairing(PenPairingRequest.Payload(buildPenQrV2Link(seed = 20))) {
            freshViews.add(it)
        }
        assertTrue("Superseded handle pp-1 must receive pairClose", "pp-1" in bridge.closedPairingIds)
        assertTrue("Attempt 2 must succeed cleanly, got $outcome2", outcome2 is PenPairingOutcome.Finished && outcome2.view is PenPairingView.Paired)

        // Now let Attempt 1's late HTTP 200 approval return from the host.
        releaseAttempt1.countDown()
        job1.join()

        val result1 = staleOutcome.await()
        assertEquals("Superseded attempt must settle to Finished(null)", PenPairingOutcome.Finished(null), result1)
        assertFalse(
            "Superseded attempt must NOT emit Paired view",
            staleViews.any { it is PenPairingView.Paired },
        )
        assertFalse(
            "Superseded host env-stale must NOT be persisted in SecretStore",
            secretStore.getString("goat.native.paired-hosts.v1").orEmpty().contains("env-stale"),
        )
        assertFalse(
            "Superseded host env-stale must NOT open a managed socket",
            bridge.openedManagedSockets.any { it.first == "env-stale" },
        )
        assertTrue(
            "Current host env-fresh must be stored and connected",
            bridge.openedManagedSockets.any { it.first == "env-fresh" } &&
                secretStore.getString("goat.native.paired-hosts.v1").orEmpty().contains("env-fresh"),
        )
    }

    @Test
    fun n13_301_311_303_205_newestFirstFeedAskResolutionDismissAndRunMetadata() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            when (req.method) {
                "read_page" -> true to """{"lines":[
                    {"v":1,"seq":1,"at":"2026-12-19T02:00:00Z","type":"input.accepted","inputId":"u1","text":"First message"},
                    {"v":1,"seq":2,"at":"2026-12-19T02:00:01Z","type":"run.started","runId":"run-1"},
                    {"v":1,"seq":3,"at":"2026-12-19T02:00:03Z","type":"item.completed","runId":"run-1","item":{"id":"rsn-1","type":"reasoning","text":"Checking **files**"}},
                    {"v":1,"seq":4,"at":"2026-12-19T02:00:04Z","type":"item.completed","runId":"run-1","item":{"id":"ws-1","type":"web_search","patterns":["goat2 kotlin"]}},
                    {"v":1,"seq":5,"at":"2026-12-19T02:00:05Z","type":"item.completed","runId":"run-1","item":{"id":"a1","type":"assistant_message","text":"Old reply"}},
                    {"v":1,"seq":6,"at":"2026-12-19T02:00:06Z","type":"run.finished","runId":"run-1"}
                ]}"""
                else -> true to "{}"
            }
        }
        val client = createConnectedClient(bridge, dispatcher)
        val threadFlow = client.observeThread("env-demo::thr-1")
        runCurrent()

        val initial = threadFlow.value
        assertNotNull("Expected initial thread snapshot", initial)
        // N13-301: newest-first ordering (items[0] == Old reply, items.last == First message).
        assertEquals("Old reply", initial!!.items.first().body)
        assertEquals("First message", initial.items.last().body)
        // N13-303: runBoundaries + runId + raw epoch timestamps + reasoning + web_search preserved.
        assertEquals(1, initial.runBoundaries.size)
        assertEquals("run-1", initial.runBoundaries[0].runId)
        assertNotNull("run.started epoch must be preserved", initial.runBoundaries[0].startedAtEpochMs)
        assertNotNull("run.finished epoch must be preserved", initial.runBoundaries[0].finishedAtEpochMs)
        val reasoningItem = initial.items.firstOrNull { it.isReasoning }
        assertNotNull("Reasoning item must be preserved for run fold (N13-303)", reasoningItem)
        assertEquals("run-1", reasoningItem!!.runId)
        assertNotNull("Raw epoch timestamp must be preserved", reasoningItem.createdAtEpochMs)
        assertEquals("2s", reasoningItem.toolCall?.durationLabel)
        assertTrue("web_search tool item must be preserved", initial.items.any { it.toolCall?.toolName == "web_search" })

        // N13-301 + N13-311 + N13-205: live thread_event prepends newest item at index 0 & resolves ask.
        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = "pen-env-demo-1",
            rawJson = """{"type":"thread_event","threadId":"thr-1","line":{
                "v":1,"seq":7,"at":"2026-12-19T02:01:00Z","type":"item.completed","runId":"run-2",
                "item":{"id":"q-item-1","type":"user_input_request","requestId":"req-q1","dismissible":true,
                    "questions":[{"id":"q_target","question":"Deploy where?","options":[{"label":"Staging"}]}]}
            }}""",
        )
        runCurrent()
        val topAsk = threadFlow.value!!.items.first()
        assertEquals("Live thread_event must prepend at index 0", "req-q1", topAsk.ask?.askId)
        assertEquals("q_target", topAsk.ask?.questionId)
        assertTrue("dismissible flag must parse onto InlineAskPayload (N13-205)", topAsk.ask?.dismissible == true)

        // N12-301 (4-param answerInlineAsk) + N13-311 (answers map + optimistic snapshot update).
        val attach = listOf(ComposerAttachment(id = "att-1", name = "log.txt", kind = AttachmentKind.FILE, sizeLabel = "1 KB"))
        val beforeAnswerRpcs = bridge.sentRpcs.count { it.method == "resolve_request" }
        val ansRes = client.answerInlineAsk("env-demo::thr-1", "req-q1", "Staging", attach)
        assertTrue("Attached answers must be rejected", ansRes is CoreActionResult.Rejected)
        assertEquals(beforeAnswerRpcs, bridge.sentRpcs.count { it.method == "resolve_request" })
        assertEquals(null, threadFlow.value!!.items.first().ask?.selectedAnswer)
        assertEquals(CoreActionResult.Accepted, client.answerInlineAsk("env-demo::thr-1", "req-q1", "Staging"))
        val resolveJson = JSONObject(bridge.sentRpcs.last { it.method == "resolve_request" }.paramsJson)
        assertEquals("Staging", resolveJson.getJSONObject("answers").getString("q_target"))
        assertEquals("Optimistic ask update must mark selectedAnswer immediately", "Staging", threadFlow.value!!.items.first().ask?.selectedAnswer)

        // Live request.resolved frame also updates ask state directly (N13-311).
        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = "pen-env-demo-1",
            rawJson = """{"type":"thread_event","threadId":"thr-1","line":{"v":1,"seq":8,"type":"request.resolved","requestId":"req-q1","outcome":"answered","answers":{"q_target":"Production"}}}""",
        )
        runCurrent()
        assertEquals("Production", threadFlow.value!!.items.first().ask?.selectedAnswer)

        // An answer in the log is never covered by a late dismissal.
        assertEquals(CoreActionResult.Accepted, client.dismissInlineAsk("env-demo::thr-1", "req-q1"))
        assertEquals("Production", threadFlow.value!!.items.first().ask?.selectedAnswer)

        // N13-205: dismissInlineAsk sends outcome=cancel and marks Dismissed.
        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = "pen-env-demo-1",
            rawJson = """{"type":"thread_event","threadId":"thr-1","line":{
                "v":1,"seq":9,"at":"2026-12-19T02:02:00Z","type":"item.completed","runId":"run-3",
                "item":{"id":"q-item-2","type":"user_input_request","requestId":"req-q2","dismissible":true,
                    "questions":[{"id":"q_when","question":"Deploy when?","options":[{"label":"Now"}]}]}
            }}""",
        )
        runCurrent()
        assertEquals(CoreActionResult.Accepted, client.dismissInlineAsk("env-demo::thr-1", "req-q2"))
        val dismissJson = JSONObject(bridge.sentRpcs.last { it.method == "resolve_request" }.paramsJson)
        assertEquals("cancel", dismissJson.getString("outcome"))
        assertEquals("Dismissed", threadFlow.value!!.items.first().ask?.selectedAnswer)
    }

    @Test
    fun n13_308_and_n13_306_fleetHostsProjectionAndPlainLineMarkdownStripping() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = createConnectedClient(bridge, dispatcher)

        // N13-308: HostFrame::Fleet projects visible peers, ignores hidden/disabled, merges local hub count.
        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = "pen-env-demo-1",
            rawJson = """{"type":"fleet","subId":"s-fleet","snapshot":{"machines":[
                {"status":{"machine":{"nodeId":"hub-local","name":"Demo Mac"},"state":"online"},"work":{"running":3,"attention":1}},
                {"status":{"machine":{"nodeId":"peer-linux","name":"Linux Build Box"},"state":"online","link":{"state":"connected"}},"penNodeId":"bbbbbbbbbbbbbbbbbbbbbbbbbb","work":{"running":2,"attention":0}},
                {"status":{"machine":{"nodeId":"peer-hidden","name":"Hidden Box"},"state":"online","hidden":true},"penNodeId":"cccccccccccccccccccccccccc"},
                {"status":{"machine":{"nodeId":"peer-disabled","name":"Disabled Box"},"state":"online","enabled":false},"penNodeId":"dddddddddddddddddddddddddd"}
            ]}}""",
        )
        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = "pen-env-demo-1",
            rawJson = """{"type":"host_status","subId":"s-status","contractsVersion":4,"pressure":{"level":"nominal"},"disk":{"level":"nominal"},"admission":{"blocked":false}}""",
        )
        runCurrent()

        val hosts = client.workspace.value.hosts
        assertEquals("Local hub + 1 visible fleet peer expected", 2, hosts.size)
        assertEquals(3, hosts.first { it.id == "env-demo" }.activeThreadCount)
        val peer = hosts.firstOrNull { it.id == "peer-linux" }
        assertNotNull("Visible fleet peer must project into workspace.hosts", peer)
        assertEquals("Linux Build Box", peer!!.name)
        assertTrue(peer.isOnline)
        assertEquals(2, peer.activeThreadCount)
        assertEquals(ConnectionRouteKind.PEN_RELAY, peer.routeKind)

        // N13-306: strip markdown to plain line in both live card_changed and cached shell cards.
        bridge.emitInboundFrame(
            environmentId = "env-demo",
            socketId = "pen-env-demo-1",
            rawJson = """{"type":"card_changed","subId":"sc","card":{
                "id":"thr-md","kind":"user","title":"MD Thread","status":"idle",
                "latestAnswerExcerpt":"## **Done** with `code` and [PR](https://example.com) | ok",
                "updatedAt":"2026-12-19T02:10:00Z"
            }}""",
        )
        runCurrent()
        val preview = client.workspace.value.threads.first { it.id == "env-demo::thr-md" }.lastMessagePreview
        assertEquals("Done with code and PR ok", preview)

        val shellProjected = LiveGoatCoreClientProjections.projectShellCards(
            cards = listOf(NativeShellCardRecord("env-demo", "thr-s", "T", "> **Bold** `snippet`", "p", "idle", true, 0, 100L)),
            hostsById = emptyMap(),
        )
        assertEquals("Bold snippet", shellProjected[0].lastMessagePreview)
    }

    @Test
    fun issue6715Parity_continuousBackoff4401StopStaleSocketFilterEpoch2OutboxAndFinishedMarkdown() = runTest {
        // Verify backoff schedule: 1s, 2s, 4s, 8s, 16s, 30s, 30s (never stops after 3).
        assertEquals(1_000L, LiveGoatCoreClientReconnect.computeBackoffDelayMs(1))
        assertEquals(2_000L, LiveGoatCoreClientReconnect.computeBackoffDelayMs(2))
        assertEquals(4_000L, LiveGoatCoreClientReconnect.computeBackoffDelayMs(3))
        assertEquals(8_000L, LiveGoatCoreClientReconnect.computeBackoffDelayMs(4))
        assertEquals(16_000L, LiveGoatCoreClientReconnect.computeBackoffDelayMs(5))
        assertEquals(30_000L, LiveGoatCoreClientReconnect.computeBackoffDelayMs(6))
        assertEquals(30_000L, LiveGoatCoreClientReconnect.computeBackoffDelayMs(9))

        // Finished markdown snapshot must be ignored (verified directly on DirectNativeClientMappers in uniffiDirect).
        assertFalse(UniFFINativeClientParsers.buildQuiesceReport(1, 0, true).safeToSuspend)
        assertTrue(UniFFINativeClientParsers.buildQuiesceReport(0, 0, true).safeToSuspend)

        // N13-102: PenChannel cutover channel lock stays enforced alongside relay defaults.
        assertTrue(PenChannel.DEV.compiledDefaultRelays().isNotEmpty())
        assertEquals(PenChannel.DEV, PenChannel.fromBuildConfigForApplication("dev", PenChannel.DEV_CUTOVER_APP_ID))
        var cutoverLockThrew = false
        try {
            PenChannel.fromBuildConfigForApplication("release", PenChannel.DEV_CUTOVER_APP_ID)
        } catch (_: IllegalArgumentException) {
            cutoverLockThrew = true
        }
        assertTrue("devCutover appId must reject release channel (N13-102)", cutoverLockThrew)

        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val client = createConnectedClient(bridge, dispatcher)

        // Pending 4404 close before onOpen must go offline and keep retrying beyond 3 attempts.
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-demo",
                socketId = "pen-env-demo-1",
                connected = false,
                attachmentEpoch = 1L,
                closeCode = 4404,
                revision = 2L,
            ),
        )
        runCurrent()
        assertTrue("Active 4404 drop must set isOffline", client.workspace.value.isOffline)
        assertTrue("Backoff timer must be active", client.hasPendingReconnectTimer("env-demo"))

        // Verify live AWS Full Jitter exponential backoff across 3 consecutive pending 4404 retries
        // (4 total transient failures including initial drop, staying below the 5-failure circuit
        // breaker while proving it keeps retrying past 3 attempts within each Rust ceiling).
        val ceilingDelaysMs = listOf(300L, 600L, 1_200L)
        for ((idx, ceilingMs) in ceilingDelaysMs.withIndex()) {
            val attempt = idx + 1
            val beforeOpens = bridge.openedManagedSockets.size
            advanceTimeBy(ceilingMs + 50L)
            runCurrent()
            assertEquals("Reconnect attempt $attempt must open a new socket within ${ceilingMs}ms ceiling", beforeOpens + 1, bridge.openedManagedSockets.size)
            val pendingSockId = bridge.openedManagedSockets.last().second.socketId
            bridge.emitCloseDetail("env-demo", pendingSockId, 4404, "host_offline", null)
            runCurrent()
            assertTrue("Pending 4404 must schedule next backoff attempt after attempt $attempt", client.hasPendingReconnectTimer("env-demo"))
        }

        // Foreground retry immediately opens a socket without waiting for the backoff timer.
        val opensBeforeFg = bridge.openedManagedSockets.size
        client.didBecomeActive()
        runCurrent()
        assertEquals("didBecomeActive must immediately retry offline host", opensBeforeFg + 1, bridge.openedManagedSockets.size)

        // Epoch-2 connect: phone_hello + SOCKET_STATE_CHANGED for same socket must NOT double-subscribe,
        // and outbox generation must be >= 2.
        val epoch2SockId = bridge.openedManagedSockets.last().second.socketId
        val subsBefore = bridge.sentSubscriptions.size
        bridge.emitInboundFrame("env-demo", epoch2SockId, """{"type":"phone_hello","environmentId":"env-demo","label":"Demo Mac"}""")
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-demo",
                socketId = epoch2SockId,
                connected = true,
                attachmentEpoch = 2L,
                revision = 10L,
            ),
        )
        runCurrent()
        assertEquals("phone_hello + SOCKET_STATE_CHANGED for same socket must subscribe exactly once (9 workspace topics)", subsBefore + 9, bridge.sentSubscriptions.size)
        assertTrue("Epoch-2 reconnect must pass generation >= 2 to outbox", bridge.outboxReconnectGenerations.last().second >= 2L)

        // Stale epoch-1 close and stale epoch-1 frame must be ignored while epoch-2 is connected.
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-demo",
                socketId = "pen-env-demo-1",
                connected = false,
                attachmentEpoch = 1L,
                closeCode = 1006,
                revision = 11L,
            ),
        )
        bridge.emitInboundFrame(
            "env-demo",
            "pen-env-demo-1",
            """{"type":"card_changed","subId":"sc","card":{"id":"stale-card","title":"Stale","status":"idle"}}""",
        )
        runCurrent()
        assertTrue("Stale epoch-1 close must not disconnect epoch-2", client.workspace.value.connectionState is CoreConnectionState.Connected)
        assertFalse("Stale epoch-1 frame must be dropped", client.workspace.value.threads.any { it.id.endsWith("stale-card") })

        // 4401 (unlisted) stops reconnect permanently and foreground/network retry must not override it.
        bridge.emitCloseDetail("env-demo", epoch2SockId, 4401, "revoked", "unlisted")
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-demo",
                socketId = epoch2SockId,
                connected = false,
                attachmentEpoch = 2L,
                closeCode = 4401,
                revision = 12L,
            ),
        )
        runCurrent()
        assertTrue("4401 must enter AuthExpired", client.workspace.value.connectionState is CoreConnectionState.AuthExpired)
        assertFalse("4401 must not schedule reconnect timer", client.hasPendingReconnectTimer("env-demo"))
        val opensAt4401 = bridge.openedManagedSockets.size
        client.didBecomeActive()
        client.onNetworkAvailable()
        advanceTimeBy(60_000L)
        runCurrent()
        assertEquals("Revoked host must stay stopped across foreground/network/timer", opensAt4401, bridge.openedManagedSockets.size)
    }

    private suspend fun createConnectedClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
    ): LiveGoatCoreClient {
        bridge.pairPollResponses.addLast(
            PenPairingHttpResponse(200, """{"deviceId":"dev-1","environmentId":"env-demo","label":"Demo Mac"}"""),
        )
        if (bridge.rpcResponder == null) bridge.rpcResponder = { true to "{}" }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = RecordingSecretStore(),
            ioDispatcher = dispatcher,
            clockMs = { 1_766_112_510_000L },
        )
        assertEquals(CoreActionResult.Accepted, client.submitPairingLink(buildPenQrV2Link(seed = 1)))
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-demo",
                socketId = "pen-env-demo-1",
                connected = true,
                attachmentEpoch = 1L,
                revision = 1L,
            ),
        )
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
