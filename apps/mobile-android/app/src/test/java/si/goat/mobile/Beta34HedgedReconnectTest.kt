package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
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
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.detail.ThreadOpenStore

/**
 * Android .34: a second socket is dialled beside a doubtful one, and the older one stays until the second is open. Everything here
 * uses only what the app offered before the change, so it also runs on the code before it.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], instrumentedPackages = ["si.goat.mobile.beta34hedge"])
class Beta34HedgedReconnectTest {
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

    private fun phone(body: suspend TestScope.(Beta34Phone) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        val phone = Beta34Phone(this)
        runCurrent()
        try {
            body(phone)
        } finally {
            phone.client.didEnterBackground()
        }
    }

    /** The open socket does not answer over the new network. One that does needs no second socket, and the supervisor withdraws that dial. */
    private fun TestScope.changeNetworkInSilence(p: Beta34Phone) {
        p.bridge.answersLinkQuestions = false
        p.client.onNetworkAvailable()
        runCurrent()
    }

    /** The computer was only slow: what it was asked gets its answer now. */
    private fun answerLate(p: Beta34Phone) {
        p.bridge.answersLinkQuestions = true
        p.bridge.sentRawTextFrames.map { JSONObject(it.second) }.filter { it.optString("type") == "subscribe_host_status" }
            .forEach { p.frame("""{"type":"host_status","subId":"${it.getString("subId")}"}""") }
    }

    // ---- The older socket stays until the second one is open ----

    @Test
    fun aNewNetworkDialsASecondSocketAndKeepsTheOpenOne() = phone { p ->
        val older = p.connect()
        val key = HostScopedThreadId.format(Beta34Phone.HUB, "thr-hedge")
        p.client.observeThread(key)
        p.answerThread("thr-hedge")
        changeNetworkInSilence(p)
        assertEquals("At once", 2, p.dials())
        assertFalse(p.isClosed(older))
        assertEquals(older, p.attached())
        assertTrue("The thread keeps its subscription", key in p.client.runtime.subscribedThreads)
        assertTrue(p.client.workspace.value.connectionState is CoreConnectionState.Connected)
        assertFalse("What the older socket still brings counts", p.client.workspace.value.isOffline)

        val second = p.connect()
        p.bridge.answersLinkQuestions = true
        assertEquals(second, p.attached())
        assertTrue(p.isClosed(older))
        assertTrue("Subscribed again over the second one", p.bridge.sentSubscriptions.any { it.scopeId == "thread:$key" && it.socketId == second })
        assertFalse(p.client.runtime.threadFlows[key]?.value?.isOffline == true)
        advanceTimeBy(60_000)
        assertEquals("No third", 2, p.dials())
    }

    @Test
    fun reconnectKeepsTheOpenSocketUntilTheNewOneAnswers() = phone { p ->
        val older = p.connect()
        p.reconnect()
        assertEquals(2, p.dials())
        assertFalse(p.isClosed(older))
        assertEquals(older, p.attached())
        val second = p.connect()
        assertTrue(p.isClosed(older))
        assertEquals(second, p.attached())
    }

    @Test
    fun aSecondSocketThatFailsLeavesTheOpenOneInUse() = phone { p ->
        val older = p.connect()
        p.client.onNetworkAvailable()
        runCurrent()
        assertEquals(2, p.dials())
        p.refuseDial()
        advanceTimeBy(30_000)
        assertFalse(p.isClosed(older))
        assertEquals(older, p.attached())
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(13_000)
        assertTrue("It is still watched", p.isClosed(older))
    }

    @Test
    fun aSecondSocketThatNeverOpensIsGivenUp() = phone { p ->
        val older = p.connect()
        p.client.onNetworkAvailable()
        runCurrent()
        val second = p.lastDial()
        assertTrue(second != older)
        advanceTimeBy(8_100)
        assertTrue(p.isClosed(second))
        assertEquals(older, p.attached())
        assertFalse(p.isClosed(older))
    }

    @Test
    fun aSilentSocketGoesOnlyWhenTheSecondOneFailedToo() = phone { p ->
        val older = p.connect()
        p.bridge.answersLinkQuestions = false
        p.client.onNetworkAvailable()
        advanceTimeBy(5_000)
        assertFalse("Three seconds of silence, but the second is on its way", p.isClosed(older))
        assertEquals(2, p.dials())
        p.refuseDial()
        assertTrue(p.isClosed(older))
        assertEquals("Dialled again at once", 3, p.dials())
    }

    /** Nothing answers over the older socket any more, so the page is asked for again over the second. */
    @Test
    fun aPageOnItsWayComesOverTheSecondSocket() = phone { p ->
        p.connect()
        val key = HostScopedThreadId.format(Beta34Phone.HUB, "thr-page")
        p.client.observeThread(key)
        fun reads() = p.bridge.sentRpcs.count { it.method == "read_page" }
        val before = reads()
        changeNetworkInSilence(p)
        assertEquals("The older socket can still bring it", before, reads())
        p.connect()
        p.bridge.answersLinkQuestions = true
        advanceTimeBy(1_500)
        assertTrue(reads() > before)
        p.answerThread("thr-page")
        assertEquals(listOf("Hi"), p.client.runtime.threadFlows.getValue(key).value?.items?.map { it.body })
    }

    /** Pull to refresh drops a silent socket and leaves the dial that is already on its way. */
    @Test
    fun aRefreshOverASilentSocketGoesOnWithTheSecondOne() = phone { p ->
        val older = p.connect()
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(1_000)
        val refresh = async { p.client.runtime.linkCheck.forceReconnectAndRefresh("pull") }
        advanceTimeBy(2_000)
        p.client.onNetworkAvailable()
        advanceTimeBy(3_500)
        assertTrue(p.isClosed(older))
        assertEquals("The one of the new network", 2, p.dials())
        assertFalse("Nothing is connected now", p.client.workspace.value.connectionState is CoreConnectionState.Connected)
        p.bridge.answersLinkQuestions = true
        val second = p.connect()
        advanceTimeBy(200)
        assertTrue(refresh.isCompleted)
        assertEquals(second, p.attached())
        assertTrue(p.client.workspace.value.connectionState is CoreConnectionState.Connected)
    }

    // ---- Coming back ----

    @Test
    fun comingBackDialsASecondSocketAfterASecondWithoutAnAnswer() = phone { p ->
        val older = p.connect()
        p.bridge.answersLinkQuestions = false
        p.leaveFor(20_000)
        advanceTimeBy(900)
        assertEquals("One second belongs to the open socket", 1, p.dials())
        advanceTimeBy(200)
        assertEquals(2, p.dials())
        assertFalse(p.isClosed(older))
        p.connect()
        assertTrue(p.isClosed(older))
    }

    @Test
    fun comingBackToASocketThatAnswersDialsNothing() = phone { p ->
        val socket = p.connect()
        p.leaveFor(20_000)
        advanceTimeBy(20_000)
        assertEquals(1, p.dials())
        assertFalse(p.isClosed(socket))
    }

    @Test
    fun nothingIsAskedOrDialledInTheBackground() = phone { p ->
        val older = p.connect()
        p.client.onNetworkAvailable()
        runCurrent()
        val second = p.lastDial()
        assertTrue(second != older)
        p.client.didEnterBackground()
        runCurrent()
        assertTrue("A dial on its way ends", p.isClosed(second))
        assertFalse(p.isClosed(older))
        val frames = p.bridge.sentRawTextFrames.size
        p.client.onNetworkAvailable()
        advanceTimeBy(600_000)
        assertEquals(2, p.dials())
        assertEquals(frames, p.bridge.sentRawTextFrames.size)
    }

    // ---- What must not be dialled ----

    @Test
    fun theRelaysLimitStopsEveryDialForAMinute() = phone { p ->
        val older = p.connect()
        changeNetworkInSilence(p)
        assertEquals(2, p.dials())
        p.refuseDial(code = 4430)
        answerLate(p)
        p.client.onNetworkAvailable()
        advanceTimeBy(10_000)
        p.leaveFor(5_000)
        p.reconnect()
        advanceTimeBy(5_000)
        assertEquals("Not for a new network, coming back or a tap", 2, p.dials())
        assertEquals(older, p.attached())
        p.drop(older)
        advanceTimeBy(30_000)
        assertEquals("Not for a lost connection", 2, p.dials())
        advanceTimeBy(15_000)
        assertEquals("After the minute it is dialled by itself", 3, p.dials())
    }

    @Test
    fun aPhoneThatWasRemovedIsNotDialledAgain() = phone { p ->
        val older = p.connect()
        changeNetworkInSilence(p)
        assertEquals(2, p.dials())
        p.refuseDial(code = 4401, refusal = "unlisted")
        p.bridge.answersLinkQuestions = true
        assertTrue(p.isClosed(older))
        assertTrue(p.client.runtime.pairingFlow.value is PairingState.AuthExpired)
        p.client.onNetworkAvailable()
        advanceTimeBy(120_000)
        assertEquals(2, p.dials())
    }

    @Test
    fun anUploadKeepsItsSocketAlone() = phone { p ->
        val socket = p.connect()
        val upload = async { p.client.uploadMediaInput(Beta34Phone.HUB, ByteArray(9), "image/png") }
        runCurrent()
        p.client.onNetworkAvailable()
        p.leaveFor(1_000)
        advanceTimeBy(5_000)
        assertEquals(1, p.dials())
        assertFalse(p.isClosed(socket))
        p.transfer.complete(JSONObject().put("status", 200).put("body", "{}"))
        runCurrent()
        assertTrue(upload.isCompleted)
    }

    /** Whether the computer did it is not known, so only the person can send it again. */
    @Test
    fun aCommandOverTheOlderSocketFailsAndIsNotSentAgain() = phone { p ->
        p.connect()
        val command = async { p.client.runtime.performCanonicalRpc(Beta34Phone.HUB, "set_secret", JSONObject().put("name", "TOKEN"), "secret-1") }
        runCurrent()
        val sent = p.bridge.sentRpcs.count { it.clientRequestId == "secret-1" }
        changeNetworkInSilence(p)
        assertFalse("The older socket can still bring the answer", command.isCompleted && sent > 0)
        assertEquals(2, p.dials())
        p.connect()
        p.bridge.answersLinkQuestions = true
        assertTrue(command.isCompleted)
        advanceTimeBy(30_000)
        assertEquals(sent, p.bridge.sentRpcs.count { it.clientRequestId == "secret-1" })
    }

    // ---- What ends a question ----

    /** Frames from before the connection died can still arrive. They say nothing about the way to the computer. */
    @Test
    fun aLateFrameDoesNotEndTheQuietCheck() = phone { p ->
        val dead = p.connect()
        advanceTimeBy(100)
        p.bridge.answersLinkQuestions = false
        advanceTimeBy(8_400)
        assertTrue("It was asked", p.bridge.sentRawTextFrames.any { "keepalive-" in it.second })
        p.frame("""{"type":"projects","subId":"sub-ws:projects:env-hub","projects":[]}""")
        advanceTimeBy(4_500)
        assertTrue("Three seconds after the last frame", p.isClosed(dead))
    }

    /** 30 KB/s: a page that takes a minute comes in pieces, and the answer waits behind them. */
    @Test
    fun aSlowLinkThatStillBringsFramesKeepsItsSocket() = phone { p ->
        val socket = p.connect()
        p.bridge.answersLinkQuestions = false
        p.client.runtime.fastRecovery.probeNow(Beta34Phone.HUB)
        repeat(60) {
            advanceTimeBy(1_000)
            p.frame("""{"type":"projects","subId":"sub-ws:projects:env-hub","projects":[]}""")
        }
        assertFalse(p.isClosed(socket))
        advanceTimeBy(8_000)
        assertTrue("Silence ends it", p.isClosed(socket))
    }

    @Test
    fun theKeysOfTheOpenSocketStayUntilTheSecondIsOpen() = phone { p ->
        val older = p.connect()
        changeNetworkInSilence(p)
        assertEquals(older, p.client.runtime.keysOfOpenSocket(Beta34Phone.HUB)?.socketId)
        val second = p.connect()
        p.bridge.answersLinkQuestions = true
        assertEquals(second, p.client.runtime.keysOfOpenSocket(Beta34Phone.HUB)?.socketId)
        assertTrue(second != older)
    }
}
