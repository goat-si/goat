package si.goat.mobile

import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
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
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectLinkHealthUniFfi
import si.goat.mobile.core.ffi.DirectSupervisorUniFfi
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.detail.ThreadOpenStore
import si.goat.mobile.features.threads.detail.ThreadSheetActionHelper

/**
 * Android .33 lane L8: a phone on 5G whose connection died without a word. The real client runs over a scripted bridge and the
 * clock of the test. Everything here uses only what the app offered before the change, so it also runs on the code before it.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], instrumentedPackages = ["si.goat.mobile.beta33fast"])
class Beta33FastRecoveryTest {
    /** Its own thread for every test: what one leaves on its way counts as syncing for the whole process. */
    private val raw = "thr-5g-${threadSeq.incrementAndGet()}"
    private val key = HostScopedThreadId.format(HUB, raw)

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        ThreadOpenStore.clearForTests()
    }

    @After
    fun tearDown() {
        ThreadOpenStore.clearForTests()
        Dispatchers.resetMain()
    }

    // ---- The connection ----

    @Test
    fun aDeadConnectionIsReplacedWhileAThreadWaits() = phone { p ->
        val dead = p.connect()
        p.client.observeThread(key)
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(6_900)
        assertFalse("Three seconds belong to the computer", p.isClosed(dead))
        advanceTimeBy(300)
        assertTrue("4 s until it is slow, 3 s without an answer", p.isClosed(dead))
        assertEquals("The next dial does not wait", 2, p.dials())

        p.bridge.answersLinkQuestions = true
        p.connect()
        advanceTimeBy(200)
        assertEquals("The new connection is asked at once", 2, p.newestReads().size)
        p.answer(p.newestReads().last(), page(1..3))
        assertEquals(listOf("Line 3", "Line 2", "Line 1"), p.texts())
    }

    @Test
    fun aSlowComputerThatAnswersKeepsItsConnection() = phone { p ->
        val socket = p.connect()
        p.client.observeThread(key)
        val before = p.questions()
        advanceTimeBy(24_000)
        assertFalse(p.isClosed(socket))
        assertEquals("One request, still waited for", 1, p.newestReads().size)
        assertTrue("At most one question in five seconds: ${p.questions() - before}", p.questions() - before in 1..5)
        p.answer(p.newestReads().single(), page(1..3))
        assertEquals(3, p.texts().size)
    }

    @Test
    fun pingsProveNothing() = phone { p ->
        val dead = p.connect()
        p.client.observeThread(key)
        p.bridge.answersLinkQuestions = false
        repeat(15) {
            advanceTimeBy(500)
            p.frame("""{"type":"ping","at":"2026-12-25T04:49:00Z"}""")
        }
        assertTrue(p.isClosed(dead))
    }

    @Test
    fun aQuietConnectionIsCheckedAfterEightSeconds() = phone { p ->
        val dead = p.connect()
        advanceTimeBy(100)
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(7_500)
        assertFalse(p.isClosed(dead))
        advanceTimeBy(5_000)
        assertTrue("8 s of silence and 3 s without an answer", p.isClosed(dead))
        assertEquals(2, p.dials())
    }

    @Test
    fun nothingRunsInTheBackground() = phone { p ->
        p.connect()
        p.client.observeThread(key)
        p.bridge.answersLinkQuestions = false
        p.client.didEnterBackground()
        runCurrent()
        val frames = p.bridge.sentRawTextFrames.size
        advanceTimeBy(600_000)
        assertEquals("No question", frames, p.bridge.sentRawTextFrames.size)
        assertEquals("No dial", 1, p.dials())
        assertEquals("No second read", 1, p.newestReads().size)
    }

    @Test
    fun aDialWithoutAnAnswerIsReplacedAfterEightSeconds() = phone { p ->
        val stalled = p.lastDial()
        advanceTimeBy(7_900)
        assertFalse(p.isClosed(stalled))
        advanceTimeBy(1_000)
        assertTrue(p.isClosed(stalled))
        assertEquals(2, p.dials())
    }

    /** Otherwise a link that needs ten seconds for a handshake would never get one. */
    @Test
    fun aSlowLinkGetsLongerForItsDials() = phone { p ->
        advanceTimeBy(60_000)
        val slow = p.lastDial()
        advanceTimeBy(9_000)
        assertFalse("The fourth dial has more than nine seconds", p.isClosed(slow))
        assertTrue("8, 16 and 30 s: ${p.dials()} dials", p.dials() in 3..5)
    }

    @Test
    fun pausesBetweenDialsEndWithTheBackoffOrTheCircuitBreaker() = phone { p ->
        // The Rust governor grows the cooldown to four times its length and adds up to a quarter. The stand-in keeps it flat.
        val longestCooldown = LiveGoatCoreClientReconnect.DEFAULT_CIRCUIT_COOLDOWN_MS * if (DirectSupervisorUniFfi.IS_DIRECT_COMPILED) 5 else 1
        val pauses = mutableListOf<Long>()
        repeat(14) {
            val before = p.dials()
            p.refuseDial()
            val failedAt = testScheduler.currentTime
            while (p.dials() == before) {
                advanceTimeBy(100)
                assertTrue("Dial ${it + 1} waits since ${testScheduler.currentTime - failedAt} ms", testScheduler.currentTime - failedAt <= (if (it < 4) LiveGoatCoreClientReconnect.FOREGROUND_RETRY_CAP_MS else longestCooldown) + 300)
            }
            pauses += testScheduler.currentTime - failedAt
        }
        assertTrue("The breaker holds after five refusals: $pauses", pauses.drop(4).all { it >= LiveGoatCoreClientReconnect.DEFAULT_CIRCUIT_COOLDOWN_MS })
    }

    /** A page that needs nine seconds must not be cut off at seven each time. */
    @Test
    fun aLinkThatStaysSilentLongerGetsMoreTime() = phone { p ->
        val first = p.connect()
        p.client.observeThread(key)
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(7_200)
        assertTrue(p.isClosed(first))
        val second = p.connect()
        advanceTimeBy(9_000)
        assertFalse("The second one gets six seconds", p.isClosed(second))
        p.answer(p.newestReads().last(), page(1..3))
        assertEquals(3, p.texts().size)
    }

    /** The answer to a question can come quickly while the page still needs its time. */
    @Test
    fun aSlowPageIsNotCutOffAgainAndAgain() = phone { p ->
        p.connect()
        p.client.observeThread(key)
        p.bridge.answersLinkQuestions = false
        val lasted = mutableListOf<Long>()
        repeat(6) {
            val socket = p.client.runtime.attachedSockets.getValue(HUB).socketId
            val since = testScheduler.currentTime
            while (!p.isClosed(socket) && testScheduler.currentTime - since < 40_000) advanceTimeBy(100)
            lasted += (testScheduler.currentTime - since) / 1_000
            if (p.isClosed(socket)) p.connect()
        }
        assertTrue("Each one gets longer: $lasted", lasted.zipWithNext().take(3).all { (a, b) -> b > a } && lasted.last() >= 25)
        p.answer(p.newestReads().last(), page(1..3))
        assertEquals(3, p.texts().size)
        val quick = p.client.runtime.attachedSockets.getValue(HUB).socketId
        // The Rust supervisor keeps its patience until the computer answers a question, which this one never does.
        advanceTimeBy(if (DirectLinkHealthUniFfi.IS_DIRECT_COMPILED) 45_000 else 13_000)
        assertTrue("After a page the first question counts again", p.isClosed(quick))
    }

    /** What is sent fills the way up, so the answer to a question comes late. Without its socket the upload would be lost. */
    @Test
    fun anUploadOnASlowLinkKeepsItsConnection() = phone { p ->
        val socket = p.connect()
        p.bridge.answersLinkQuestions = false
        val upload = async { p.client.uploadMediaInput(HUB, ByteArray(9), "image/png") }
        advanceTimeBy(25_000)
        assertFalse(p.isClosed(socket))
        p.transfer.complete(JSONObject().put("status", 200).put("body", """{"path":"inputs/a.png"}"""))
        runCurrent()
        assertTrue("${upload.await()}", upload.await() is CoreValueResult.Success)
        advanceTimeBy(30_000)
        assertTrue("A dead one is replaced all the same", p.isClosed(socket))
    }

    @Test
    fun aDownloadThatRunsKeepsThePatienceOfASlowLink() = phone { p ->
        p.connect()
        p.client.observeThread(key)
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(7_200)
        val second = p.connect()
        val download = async { p.client.fetchMediaLibrary(HUB, MediaLibraryQuery()) }
        runCurrent()
        p.answer(p.newestReads().last(), page(1..3))
        p.client.runtime.fastRecovery.probeNow(HUB)
        advanceTimeBy(5_000)
        assertFalse("A small page does not show that the file needs no time", p.isClosed(second))
        advanceTimeBy(1_500)
        assertTrue(p.isClosed(second))
        advanceTimeBy(1_000)
        assertTrue(download.isCompleted)
    }

    /** A thread asks for small files again and again while its page needs its time. */
    @Test
    fun aSmallDownloadDoesNotTakeThePatienceOfAPage() = phone { p ->
        p.connect()
        p.client.observeThread(key)
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(7_200)
        val second = p.connect()
        val download = async { p.client.fetchMediaLibrary(HUB, MediaLibraryQuery()) }
        advanceTimeBy(500)
        p.transfer.complete(JSONObject().put("status", 404))
        runCurrent()
        assertTrue(download.isCompleted)
        advanceTimeBy(8_500)
        assertFalse("The page still has six seconds after its four", p.isClosed(second))
    }

    @Test
    fun anUploadThatStartsAfterTheQuestionGetsTheLongTimeToo() = phone { p ->
        val socket = p.connect()
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(9_000)
        assertFalse(p.isClosed(socket))
        val upload = async { p.client.uploadMediaInput(HUB, ByteArray(9), "image/png") }
        advanceTimeBy(15_000)
        assertFalse(p.isClosed(socket))
        p.transfer.complete(JSONObject().put("status", 200).put("body", "{}"))
        runCurrent()
        assertTrue(upload.isCompleted)
    }

    @Test
    fun aQuickAnswerEndsTheLongTimeOfAQuietConnection() = phone { p ->
        val first = p.connect()
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(12_600)
        assertTrue(p.isClosed(first))
        p.bridge.answersLinkQuestions = true
        val second = p.connect()
        advanceTimeBy(17_000)
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(12_000)
        assertTrue("Three seconds again", p.isClosed(second))
    }

    @Test
    fun pullToRefreshReplacesADeadConnectionAfterEightSecondsAtMost() = phone { p ->
        p.connect()
        p.client.observeThread(key)
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(7_200)
        p.connect()
        advanceTimeBy(10_300)
        val third = p.connect()
        val pull = async { p.client.runtime.linkCheck.forceReconnectAndRefresh("pull") }
        advanceTimeBy(7_800)
        assertFalse(p.isClosed(third))
        advanceTimeBy(500)
        assertTrue(p.isClosed(third))
        pull.cancel()
    }

    @Test
    fun pullToRefreshHasThePatienceOfASlowLink() = phone { p ->
        p.connect()
        p.client.observeThread(key)
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(7_200)
        val second = p.connect()
        val pull = async { p.client.runtime.linkCheck.forceReconnectAndRefresh("pull") }
        advanceTimeBy(5_500)
        assertFalse(p.isClosed(second))
        advanceTimeBy(1_000)
        assertTrue(p.isClosed(second))
        pull.cancel()
    }

    /** The images of a computer behind another one load again when that one connects, and no other. */
    @Test
    fun aRelayedComputerFollowsTheConnectionThatCarriesIt() = phone { p ->
        p.connect()
        p.frame("""{"type":"fleet_summary","subId":"sub-fleet","seq":1,"machines":[{"machine":{"nodeId":"peer-1","name":"GPU Box"},"state":"online","running":0}]}""")
        val seen = mutableListOf<Long>()
        val watch = launch { p.client.observeConnection("peer-1").toList(seen) }
        runCurrent()
        val hub = p.client.runtime.fastRecovery.connections.value.getValue(HUB)
        assertEquals(hub, seen.last())
        p.client.runtime.fastRecovery.onConnected("env-other")
        runCurrent()
        assertEquals(hub, seen.last())
        watch.cancel()
    }

    // ---- The thread ----

    @Test
    fun aFailedThreadIsAskedForAgainWithShortPauses() = phone { p ->
        p.connect()
        p.client.observeThread(key)
        for (pause in listOf(1_000L, 2_000L, 4_000L, 8_000L, 8_000L)) {
            val before = p.newestReads().size
            p.refuse(p.newestReads().last(), "remote_unreachable")
            advanceTimeBy(pause - 100)
            assertEquals("Not before $pause ms", before, p.newestReads().size)
            advanceTimeBy(200)
            assertEquals("After $pause ms", before + 1, p.newestReads().size)
        }
        p.answer(p.newestReads().last(), page(1..3))
        advanceTimeBy(20_000)
        assertEquals("It is here", 6, p.newestReads().size)
    }

    @Test
    fun aThreadNobodyLooksAtIsNotAskedForAgain() = phone { p ->
        p.connect()
        p.client.observeThread(key)
        p.refuse(p.newestReads().last(), "remote_unreachable")
        p.client.runtime.clearActiveThreadPresence(HUB, raw)
        advanceTimeBy(30_000)
        assertEquals(1, p.newestReads().size)
    }

    @Test
    fun aDeletedThreadIsNotAskedForAgain() = phone { p ->
        p.connect()
        p.client.observeThread(key)
        p.refuse(p.newestReads().last(), "thread_not_found")
        advanceTimeBy(30_000)
        assertEquals(1, p.newestReads().size)
    }

    @Test
    fun aThreadWhoseReplayNeverEndsGetsItsNewestPage() = phone { p ->
        val socket = p.connect()
        p.client.observeThread(key)
        p.answer(p.newestReads().last(), page(1..3))
        p.frame("""{"type":"thread_caught_up","threadId":"$raw","cursor":{"epoch":"e","seq":3}}""")
        val reads = p.newestReads().size
        p.drop(socket)
        advanceTimeBy(3_000)
        p.connect()
        advanceTimeBy(3_900)
        assertEquals("The replay has its time", reads, p.newestReads().size)
        advanceTimeBy(300)
        assertEquals(reads + 1, p.newestReads().size)
        p.answer(p.newestReads().last(), page(1..6))
        assertEquals("Line 6", p.texts().first())
    }

    @Test
    fun aReplayThatEndsNeedsNoPage() = phone { p ->
        val socket = p.connect()
        p.client.observeThread(key)
        p.answer(p.newestReads().last(), page(1..3))
        val reads = p.newestReads().size
        p.drop(socket)
        advanceTimeBy(3_000)
        p.connect()
        p.frame("""{"type":"thread_caught_up","threadId":"$raw","cursor":{"epoch":"e","seq":3}}""")
        advanceTimeBy(30_000)
        assertEquals(reads, p.newestReads().size)
    }

    @Test
    fun retryOnASlowThreadAsksTheConnectionAtOnce() = phone { p ->
        val dead = p.connect()
        p.client.observeThread(key)
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(1_000)
        ThreadSheetActionHelper.retryThreadLoad(p.client, key, hasRetainedSnapshot = true)
        advanceTimeBy(3_200)
        assertTrue("The person does not wait for the 4 s", p.isClosed(dead))
    }

    @Test
    fun comingBackAsksAgainForAThreadThatFailed() = phone { p ->
        p.connect()
        p.client.observeThread(key)
        p.refuse(p.newestReads().last(), "remote_unreachable")
        p.client.didEnterBackground()
        advanceTimeBy(60_000)
        assertEquals(1, p.newestReads().size)
        p.client.willEnterForeground()
        p.client.didBecomeActive()
        runCurrent()
        assertEquals(2, p.newestReads().size)
    }

    // ---- The bot chat ----

    @Test
    fun aBotChatOverADeadConnectionLoadsOverTheNextOne() = phone { p ->
        val dead = p.connect()
        p.showBot()
        val chat = GoatBotFullViewModel(p.client.goatBotFull(null, HUB))
        p.bridge.answersLinkQuestions = false
        chat.load()
        runCurrent()
        assertEquals(1, p.botReads().size)
        advanceTimeBy(7_200)
        assertTrue("A chat that waits asks for its connection too", p.isClosed(dead))
        p.bridge.answersLinkQuestions = true
        p.connect()
        p.showBot()
        advanceTimeBy(300)
        assertTrue("The new connection is asked at once", p.botReads().size > 1)
        p.answerAll()
        assertEquals(listOf("Line 1", "Line 2"), chat.uiState.value.snapshot?.entries.orEmpty().filterIsInstance<GoatBotEntry.Bot>().map { it.text })
    }

    @Test
    fun aBotChatThatFailedIsLoadedAgainWithShortPauses() = phone { p ->
        p.connect()
        p.showBot()
        val chat = GoatBotFullViewModel(p.client.goatBotFull(null, HUB))
        chat.load()
        runCurrent()
        for (pause in listOf(500L, 1_000L, 2_000L, 4_000L, 8_000L, 8_000L)) {
            val before = p.botReads().size
            p.answerAll(refused = "read_page")
            advanceTimeBy(pause - 100)
            assertEquals("Not before $pause ms", before, p.botReads().size)
            advanceTimeBy(200)
            assertEquals("After $pause ms", before + 1, p.botReads().size)
        }
        p.answerAll()
        val reads = p.botReads().size
        advanceTimeBy(20_000)
        assertEquals(reads, p.botReads().size)
        assertEquals(false, chat.uiState.value.snapshot?.historyFailed)
    }

    // ---- Downloads ----

    /** Whoever wants the same file next waits behind the running download, so one that cannot end must not go on for two minutes. */
    @Test
    fun aDownloadEndsWithItsConnection() = runTest {
        val host = PersistedPairedHost(HUB, "Mac", "node", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=", "dev", listOf("wss://relay.example"), emptyList(), ConnectionRouteKind.PEN_RELAY)
        var socket: String? = "one"
        val http = LivePenHttp(
            PenChannel.DEV, { host }, { PenPhoneIdentityRecord("phone", "", "", "key") }, { socket },
            UnconfinedTestDispatcher(testScheduler), execute = { _, _ -> CompletableDeferred<JSONObject>().await() },
        )
        val sink = File.createTempFile("download", ".bin")
        val download = async { runCatching { http.fetchToFile(HUB, "/api/assets/tok/a.png", sink) } }
        advanceTimeBy(5_000)
        assertFalse("A slow download goes on", download.isCompleted)
        socket = null
        advanceTimeBy(1_100)
        assertTrue(download.isCompleted)
        assertTrue(download.await().isFailure)
    }

    /** The computer makes the picture or video whatever happens to the connection, and the answer comes on a way of its own. */
    @Test
    fun aMediaStudioJobOutlivesItsConnectionAndIsNoUpload() = runTest {
        val host = PersistedPairedHost(HUB, "Mac", "node", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=", "dev", listOf("wss://relay.example"), emptyList(), ConnectionRouteKind.PEN_RELAY)
        var socket = "one"
        var tracked = 0
        val answer = CompletableDeferred<JSONObject>()
        val http = LivePenHttp(
            PenChannel.DEV, { host }, { PenPhoneIdentityRecord("phone", "", "", "key") }, { socket }, UnconfinedTestDispatcher(testScheduler),
            transfers = { _, _, _, transfer -> tracked += 1; transfer() }, execute = { _, _ -> answer.await() },
        )
        val video = async { runCatching { http.post(HUB, "/api/media-gen/generate-video", "application/json", ByteArray(2)) } }
        val upload = async { runCatching { http.post(HUB, "/api/media-gen/inputs", "image/png", ByteArray(2)) } }
        runCurrent()
        assertEquals("Only the upload holds back a check of the connection", 1, tracked)
        socket = "two"
        answer.complete(JSONObject().put("status", 200).put("body", "{}"))
        runCurrent()
        assertEquals(200, video.await().getOrThrow().first)
        assertTrue("An upload belongs to its connection", upload.await().isFailure)
    }

    // ---- Harness ----

    private fun phone(body: suspend TestScope.(Phone) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        val phone = Phone(this)
        runCurrent()
        try {
            body(phone)
        } finally {
            phone.client.didEnterBackground()
        }
    }

    private inner class Phone(private val scope: TestScope) {
        val bridge = FakeNativeClientBridge()
        /** The answer to every transfer beside the socket. */
        val transfer = CompletableDeferred<JSONObject>()
        private var revision = 0L
        private val answered = HashSet<String>()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store(), ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler),
            clockMs = { START_MS + scope.testScheduler.currentTime }, penHttpExecute = { _, _ -> transfer.await() },
        )

        fun dials() = bridge.openedManagedSockets.size
        fun lastDial(): String = bridge.openedManagedSockets.last().second.socketId
        fun isClosed(socket: String) = bridge.closedSocketIds.any { it.first == socket }

        private fun state(socket: String, connected: Boolean) {
            revision += 1
            bridge.emitChange(NativeClientChange(
                revision = revision, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = HUB, socketId = socket,
                attachmentEpoch = if (connected) revision else 0L, connected = connected, closeCode = if (connected) null else 1006,
            ))
            scope.runCurrent()
        }

        fun connect(): String = lastDial().also {
            state(it, connected = true)
            assertEquals("The dial was still wanted", it, client.runtime.attachedSockets[HUB]?.socketId)
            frame("""{"type":"phone_hello","environmentId":"$HUB","label":"Mac Studio"}""")
        }
        fun drop(socket: String) = state(socket, connected = false)
        fun refuseDial() {
            bridge.emitCloseDetail(HUB, lastDial(), 1006, "network_error", null)
            scope.runCurrent()
        }

        fun frame(json: String) {
            bridge.emitInboundFrame(HUB, client.runtime.attachedSockets[HUB]?.socketId ?: return, json)
            scope.runCurrent()
        }

        fun questions() = bridge.sentRawTextFrames.count { "link-check-" in it.second && "subscribe_host_status" in it.second }
        fun newestReads() = bridge.sentRpcs.filter { it.method == "read_page" && JSONObject(it.paramsJson).let { p -> p.getLong("before") > 1_000_000 && p.getInt("limit") == 30 } }
        fun botReads() = bridge.sentRpcs.filter { it.method == "read_page" && JSONObject(it.paramsJson).let { p -> p.getString("threadId") == BOT_THREAD && p.getInt("limit") == 100 } }
        fun texts() = requireNotNull(client.runtime.threadFlows.getValue(key).value).items.map { it.body }

        fun answer(request: FakeNativeClientBridge.SentRpc, json: String) = respond(request, NativeClientChange(kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, ok = true, resultJson = json))
        fun refuse(request: FakeNativeClientBridge.SentRpc, code: String) =
            respond(request, NativeClientChange(kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, ok = false, errorCodeText = code, errorMessage = "refused"))

        private fun respond(request: FakeNativeClientBridge.SentRpc, answer: NativeClientChange) {
            answered += request.requestId
            revision += 1
            bridge.emitChange(answer.copy(
                revision = 1_000L + revision, environmentId = HUB, requestId = request.requestId, method = request.method,
            ))
            scope.runCurrent()
        }

        fun answerAll(refused: String? = null) {
            while (true) {
                val next = bridge.sentRpcs.firstOrNull { it.requestId !in answered } ?: return
                when (next.method) {
                    refused -> refuse(next, "remote_unreachable")
                    "read_page" -> answer(next, page(1..2, BOT_THREAD))
                    "list_bots" -> answer(next, JSONObject().put("bots", JSONArray().put(bot())).toString())
                    else -> answer(next, "{}")
                }
            }
        }

        private fun bot() = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("purpose", "").put("sessionThreadId", BOT_THREAD)

        fun showBot() {
            frame("""{"type":"cards_reset","subId":"sub-cards"}""")
            frame(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot()).toString())
            frame("""{"type":"cards_caught_up","subId":"sub-cards"}""")
        }
    }

    private fun store() = object : SecureSecretStore {
        private val data = HashMap<String, String>()
        init {
            data[LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS] = JSONArray().put(
                JSONObject().put("environmentId", HUB).put("label", "Mac Studio").put("nodeId", "node-$HUB")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=").put("deviceId", "phone-1")
                    .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString()
        }
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
        override fun remove(key: String) = data.remove(key) != null
        override fun contains(key: String) = key in data
    }

    private fun line(seq: Int) =
        """{"seq":$seq,"type":"item.completed","at":"2026-12-25T04:49:00Z","item":{"id":"m-$seq","type":"assistant_message","status":"completed","text":"Line $seq"}}"""
    private fun page(seqs: IntRange, thread: String = raw) = """{"threadId":"$thread","hasMore":false,"lines":[${seqs.joinToString { line(it) }}]}"""

    private companion object {
        val threadSeq = java.util.concurrent.atomic.AtomicInteger()
        const val HUB = "env-hub"
        const val BOT_THREAD = "thr-bot"
        const val START_MS = 1_798_174_140_000L
    }
}
