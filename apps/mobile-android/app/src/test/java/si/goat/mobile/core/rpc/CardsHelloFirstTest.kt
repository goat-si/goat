package si.goat.mobile.core.rpc

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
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
import si.goat.mobile.Beta26Computer
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange

/** The cards request of a connection waits for the hello, and what an ended request still sends changes nothing. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CardsHelloFirstTest {
    private fun JSONObject.can(vararg names: String) = put("capabilities", JSONArray(names.toList()))
    private fun Beta26Computer.requests() = bridge.sentSubscriptions.filter { it.environmentId == ENV && it.topic == "subscribe_cards" }
    private fun Beta26Computer.lastPage() = JSONObject(requests().last().paramsJson ?: "{}").optJSONObject("projectPage")
    private fun Beta26Computer.subId() = client.runtime.rpcCoordinator.subscriptionIdForScope(ENV, "ws:cards:$ENV")
    private fun Beta26Computer.roster() = client.runtime.frames.botRoster.machines.value.getValue(ENV)
    private fun Beta26Computer.shown() = client.workspace.value.threads.map { it.title }.toSet()
    private fun Beta26Computer.card(subId: String?, id: String) = emit(
        JSONObject().put("type", "cards_changed").put("subId", subId)
            .put("cards", JSONArray().put(JSONObject().put("id", id).put("title", id).put("status", "idle").put("appliedSeq", 1))),
    )
    private fun Beta26Computer.caughtUp(subId: String?) = emit(
        JSONObject().put("type", "cards_caught_up").put("subId", subId).put("cursor", JSONObject().put("epoch", "e").put("cardSeq", 9)),
    )
    private fun TestScope.silentComputer() = Beta26Computer.start(this, saysHello = false)

    @Test
    fun nothingIsAskedForCardsBeforeTheHelloAndOnceAfterIt() = runTest(UnconfinedTestDispatcher()) {
        val computer = silentComputer()
        advanceTimeBy(9_000)
        assertEquals(0, computer.requests().size)
        assertTrue("everything else does not wait", computer.bridge.sentSubscriptions.any { it.topic == "subscribe_inbox" })
        assertTrue("a refresh waits too", computer.client.runtime.refreshCardsAndBotsInPlace(ENV))
        assertEquals(0, computer.requests().size)
        computer.hello { can("zero_idle_bootstrap/1") }
        assertEquals(1, computer.requests().size)
        assertTrue(computer.lastPage()!!.getBoolean("zeroIdleChildren"))
        advanceTimeBy(60_000)
        assertEquals("the end of the wait asks nothing more", 1, computer.requests().size)
    }

    @Test
    fun aComputerWithoutAHelloIsAskedAfterTheWaitAndALateHelloAsksForMore() = runTest(UnconfinedTestDispatcher()) {
        val computer = silentComputer()
        advanceTimeBy(LiveCardsFirstRequest.HELLO_WAIT_MS)
        runCurrent()
        assertEquals(setOf("kind", "sort"), computer.lastPage()!!.keys().asSequence().toSet())
        computer.hello { can("zero_idle_bootstrap/1") }
        assertEquals(2, computer.requests().size)
        assertTrue(computer.lastPage()!!.getBoolean("zeroIdleChildren"))
    }

    @Test
    fun theBotsAreNotFailedWhileTheRequestWaits() = runTest(UnconfinedTestDispatcher()) {
        val computer = silentComputer()
        advanceTimeBy(9_000)
        assertNull(computer.roster().error)
        computer.hello()
        computer.caughtUp(computer.subId())
        assertTrue(computer.roster().ready)
        assertNull(computer.roster().error)
    }

    @Test
    fun aRequestThatWasReplacedCanNoLongerChangeTheList() = runTest(UnconfinedTestDispatcher()) {
        val computer = silentComputer()
        computer.bridge.numbersSubscriptions = true
        computer.hello { can("zero_idle_bootstrap/1") }
        val old = computer.subId()
        computer.card(old, "first")
        computer.client.runtime.refreshCardsAndBotsInPlace(ENV)
        val now = computer.subId()
        assertFalse(old == now)
        computer.card(old, "late")
        computer.emit(JSONObject().put("type", "cards_reset").put("subId", old))
        computer.emit(JSONObject().put("type", "bot_changed").put("subId", old).put("bot", computer.bot()))
        assertEquals(setOf("first"), computer.shown())
        assertNull("the bots wait for the new answer", computer.roster().subscription)
        computer.card(now, "second")
        computer.caughtUp(now)
        assertEquals(setOf("second"), computer.shown())
        computer.card("a-page-of-a-list", "paged")
        assertTrue("pages have ids of their own", "paged" in computer.shown())
    }

    @Test
    fun aHubChangeWhileTheConnectionIsSetUpAsksNothingEarly() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this, pairsMacmini = true, saysHello = false)
        computer.connect(Beta26Computer.MINI)
        computer.bridge.numbersSubscriptions = true
        computer.bridge.onTransportOffer = {
            computer.bridge.onTransportOffer = null
            LiveGoatCoreClientRuntimeSocketLifecycle.handoffHubRemoteCards(computer.client.runtime, Beta26Computer.MINI)
        }
        computer.client.runtime.onHostConnected(computer.client.runtime.attachedSockets.getValue(ENV))
        assertNull("the hub changed on the way", computer.bridge.onTransportOffer)
        assertEquals(0, computer.requests().size)
        computer.hello { can("zero_idle_bootstrap/1") }
        assertEquals(1, computer.requests().size)
    }

    /** Sets the connection up again while the other computer is the hub, with [onTheWay] in the middle of it. */
    private fun TestScope.setUpWhileMacminiIsTheHub(onTheWay: (Beta26Computer) -> Unit): Beta26Computer {
        val computer = Beta26Computer.start(this, pairsMacmini = true, saysHello = false)
        computer.connect(Beta26Computer.MINI)
        computer.bridge.numbersSubscriptions = true
        computer.makeHub(Beta26Computer.MINI)
        computer.bridge.onTransportOffer = {
            computer.bridge.onTransportOffer = null
            onTheWay(computer)
            assertEquals("nothing goes out before the setup is over", 0, computer.requests().size)
        }
        computer.client.runtime.onHostConnected(computer.client.runtime.attachedSockets.getValue(ENV))
        assertNull(computer.bridge.onTransportOffer)
        return computer
    }

    private fun Beta26Computer.makeHub(env: String) = LiveGoatCoreClientRuntimeSocketLifecycle.handoffHubRemoteCards(client.runtime, env)
    private fun Beta26Computer.asksForLinkedComputers() = JSONObject(requests().single().paramsJson!!).getBoolean("includeRemote")

    @Test
    fun aNewHubThatSaysHelloDuringTheSetupIsAskedOnceForTheLinkedComputers() = runTest(UnconfinedTestDispatcher()) {
        val computer = setUpWhileMacminiIsTheHub { it.makeHub(ENV); it.hello { can("zero_idle_bootstrap/1") } }
        assertTrue(computer.asksForLinkedComputers())
    }

    @Test
    fun aComputerThatBecomesTheHubAfterItsHelloDuringTheSetupIsAskedOnceForTheLinkedComputers() = runTest(UnconfinedTestDispatcher()) {
        val computer = setUpWhileMacminiIsTheHub { it.hello { can("zero_idle_bootstrap/1") }; it.makeHub(ENV) }
        assertTrue(computer.asksForLinkedComputers())
    }

    @Test
    fun aRefreshDuringTheSetupDoesNotEndTheWait() = runTest(UnconfinedTestDispatcher()) {
        val computer = setUpWhileMacminiIsTheHub {
            val runtime = it.client.runtime
            LiveGoatCoreClientRuntimeSocketLifecycle.onHostConnected(runtime, runtime.attachedSockets.getValue(ENV), replaceSubscriptions = true)
            it.makeHub(ENV)
        }
        computer.hello { can("zero_idle_bootstrap/1") }
        assertTrue(computer.asksForLinkedComputers())
    }

    @Test
    fun aHubChangeRightAfterANewConnectionTookOverAsksNothingEarly() = runTest(UnconfinedTestDispatcher()) {
        val computer = Beta26Computer.start(this, pairsMacmini = true, saysHello = false)
        computer.connect(Beta26Computer.MINI)
        computer.makeHub(Beta26Computer.MINI)
        val runtime = computer.client.runtime
        runtime.pendingSockets[ENV] = "second"
        computer.bridge.onSocketClosed = {
            computer.bridge.onSocketClosed = null
            computer.makeHub(ENV)
        }
        computer.bridge.emitChange(
            NativeClientChange(
                revision = 2L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = "second", attachmentEpoch = 2L, connected = true,
            ),
        )
        runCurrent()
        assertEquals("second", runtime.attachedSockets.getValue(ENV).socketId)
        assertNull("the hub changed on the way", computer.bridge.onSocketClosed)
        assertEquals(0, computer.requests().size)
    }

    @Test
    fun aRefreshOfTheConnectionLeavesTheRequestThatWaits() = runTest(UnconfinedTestDispatcher()) {
        val older = silentComputer()
        val runtime = older.client.runtime
        LiveGoatCoreClientRuntimeSocketLifecycle.onHostConnected(runtime, runtime.attachedSockets.getValue(ENV), replaceSubscriptions = true)
        assertEquals(0, older.requests().size)
        assertNull(older.roster().error)
        advanceTimeBy(LiveCardsFirstRequest.HELLO_WAIT_MS)
        runCurrent()
        assertEquals(1, older.requests().size)
    }

    @Test
    fun noCursorIsKeptFromAnAnswerWithOnlyActiveThreads() = runTest(UnconfinedTestDispatcher()) {
        val active = silentComputer()
        active.hello { can("zero_idle_bootstrap/1") }
        active.caughtUp(active.subId())
        assertNull(active.client.runtime.frames.cardsCursorFor(ENV))
    }

    @Test
    fun aComputerThatSendsChangesIsStillAskedFromItsCursor() = runTest(UnconfinedTestDispatcher()) {
        val older = silentComputer()
        older.hello { can("launch_pages/1") }
        older.caughtUp(older.subId())
        older.client.runtime.refreshCardsAndBotsInPlace(ENV)
        assertEquals(9, JSONObject(older.requests().last().cursor!!).getInt("cardSeq"))
        assertNull(older.lastPage())
    }
}
