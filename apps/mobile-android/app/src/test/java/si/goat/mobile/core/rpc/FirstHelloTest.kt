package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer
import si.goat.mobile.Beta26Computer.Companion.AT
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/**
 * The hello is the first frame of a connection and comes on another thread than the news that the connection is up. Wherever it
 * falls in the setup, the thread list is asked for at once and the phone knows what it may do. Each test puts it at one fixed point.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en")
class FirstHelloTest {
    @Before
    @After
    fun forgetHosts() = ThreadHostAccessStore.clearForTesting()

    private val Beta26Computer.runtime get() = client.runtime

    /** A computer that never said hello on its connection, while the next one is dialled. */
    private fun TestScope.dialling(): Beta26Computer =
        Beta26Computer.start(this, saysHello = false).also { it.runtime.pendingSockets[ENV] = NEXT }

    private fun Beta26Computer.connects() = bridge.emitChange(
        NativeClientChange(
            revision = 2L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = NEXT, attachmentEpoch = 2L, connected = true,
        ),
    )

    private fun Beta26Computer.saysHello(socketId: String = NEXT, scope: String = "orchestration:operate") = bridge.emitInboundFrame(
        ENV, socketId,
        JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Mac Studio").put("scopes", JSONArray().put(scope))
            .put("hello", JSONObject().put("capabilities", JSONArray().put("zero_idle_bootstrap/1"))).toString(),
    )

    private fun Beta26Computer.asksAQuestion() = bridge.emitInboundFrame(
        ENV, NEXT,
        JSONObject().put("type", "inbox").put("subId", "sub-inbox").put(
            "items",
            JSONArray().put(
                JSONObject().put("id", "pending:thr-1:r1").put("kind", "question").put("source", "pending_request").put("requestId", "r1")
                    .put("from", JSONObject().put("threadId", "thr-1").put("threadTitle", "Release")).put("title", "Which track?").put("context", "")
                    .put("options", JSONArray()).put("status", "open").put("createdAt", AT).put("updatedAt", AT),
            ),
        ).toString(),
    )

    private fun Beta26Computer.requests() = bridge.sentSubscriptions.filter { it.topic == "subscribe_cards" && it.socketId == NEXT }

    /** No time has passed, so nothing here comes from the end of a wait. */
    private fun TestScope.assertTheHelloCounted(computer: Beta26Computer) {
        runCurrent()
        assertEquals(NEXT, computer.runtime.attachedSockets.getValue(ENV).socketId)
        val page = JSONObject(computer.requests().single().paramsJson!!).getJSONObject("projectPage")
        assertTrue("the list is asked for in the way the hello allows", page.getBoolean("zeroIdleChildren"))
        computer.asksAQuestion()
        runCurrent()
        assertEquals("the Inbox can answer", listOf(true), computer.client.inboxQueue.value.items.map { it.canOperate })
        val bots = computer.runtime.frames.botRoster.machines.value.getValue(ENV)
        assertEquals(NEXT, bots.socket)
        assertTrue("the bots know what the phone may do", bots.permissionsKnown && bots.operate)
    }

    @Test
    fun aHelloBeforeTheConnectionIsKnownToBeUpCounts() = runTest(UnconfinedTestDispatcher()) {
        val computer = dialling()
        computer.saysHello()
        computer.connects()
        assertTheHelloCounted(computer)
    }

    @Test
    fun aHelloWhileTheConnectionMovesFromDialledToAttachedCounts() = runTest(UnconfinedTestDispatcher()) {
        val computer = dialling()
        val pending = HookedMap(computer.runtime.pendingSockets).also { computer.runtime.replace("pendingSockets", it) }
        pending.afterRemove = { computer.saysHello() }
        computer.connects()
        assertNull("the hello came on the way", pending.afterRemove)
        assertTheHelloCounted(computer)
    }

    @Test
    fun aHelloThatIsLookedUpWhileTheConnectionMovesCounts() = runTest(UnconfinedTestDispatcher()) {
        val computer = dialling()
        val pending = HookedMap(computer.runtime.pendingSockets).also { computer.runtime.replace("pendingSockets", it) }
        val attached = HookedMap(computer.runtime.attachedSockets).also { computer.runtime.replace("attachedSockets", it) }
        // The whole move happens between the two looks, whichever comes first.
        val moves = {
            pending.afterGet = null
            attached.afterGet = null
            computer.connects()
            runCurrent()
        }
        pending.afterGet = moves
        attached.afterGet = moves
        assertTrue(computer.runtime.isCurrentOrPendingSocket(ENV, NEXT))
        assertEquals(NEXT, computer.runtime.attachedSockets.getValue(ENV).socketId)
    }

    @Test
    fun aHelloAfterTheConnectionIsAttachedAndBeforeItIsSetUpCounts() = runTest(UnconfinedTestDispatcher()) {
        val computer = dialling()
        computer.bridge.onSocketClosed = {
            computer.bridge.onSocketClosed = null
            assertEquals(NEXT, computer.runtime.attachedSockets.getValue(ENV).socketId)
            assertTrue("not set up yet", computer.runtime.connectedSocketIdsByEnv[ENV] != NEXT)
            computer.saysHello()
        }
        computer.connects()
        assertNull("the hello came on the way", computer.bridge.onSocketClosed)
        assertTheHelloCounted(computer)
    }

    @Test
    fun aLateHelloOfTheReplacedConnectionChangesNothing() = runTest(UnconfinedTestDispatcher()) {
        val computer = dialling()
        val old = computer.runtime.attachedSockets.getValue(ENV).socketId
        computer.connects()
        computer.saysHello()
        computer.saysHello(socketId = old, scope = "orchestration:read")
        assertFalse(computer.runtime.isCurrentOrPendingSocket(ENV, old))
        assertTheHelloCounted(computer)
    }

    @Test
    fun aConnectionThatIsClosedWhileItIsAttachedDoesNotStay() = runTest(UnconfinedTestDispatcher()) {
        val computer = dialling()
        val attached = HookedMap(computer.runtime.attachedSockets).also { computer.runtime.replace("attachedSockets", it) }
        attached.beforePut = { LiveGoatCoreClientRuntimeSocketLifecycle.teardownForRedial(computer.runtime, ENV, "closed on the way") }
        computer.connects()
        runCurrent()
        assertNull("it was closed on the way", attached.beforePut)
        assertTrue(computer.bridge.closedSocketIds.any { it.first == NEXT })
        assertNull(computer.runtime.attachedSockets[ENV])
        assertNull(computer.runtime.connectedSocketIdsByEnv[ENV])
        assertNull(computer.runtime.frames.botRoster.machines.value[ENV])
        assertEquals(0, computer.requests().size)
    }

    @Test
    fun theConnectionItWasToReplaceIsClosedTooWhenBothEndOnTheWay() = runTest(UnconfinedTestDispatcher()) {
        val computer = dialling()
        val old = computer.runtime.attachedSockets.getValue(ENV).socketId
        val attached = HookedMap(computer.runtime.attachedSockets).also { computer.runtime.replace("attachedSockets", it) }
        attached.afterPut = { LiveGoatCoreClientRuntimeSocketLifecycle.teardownForRedial(computer.runtime, ENV, "closed on the way") }
        computer.connects()
        runCurrent()
        assertNull("it was closed on the way", attached.afterPut)
        assertEquals("neither stays open", setOf(old, NEXT), computer.bridge.closedSocketIds.map { it.first }.toSet())
        assertNull(computer.runtime.attachedSockets[ENV])
        assertNull("nothing names the old one", computer.runtime.connectedSocketIdsByEnv[ENV])
        assertNull(computer.runtime.frames.botRoster.machines.value[ENV])
        assertFalse("shown as offline, so it is dialled again", computer.client.workspace.value.hosts.single().isOnline)
    }

    /** Runs one action at a fixed point of the next access. */
    private class HookedMap<V : Any>(from: Map<String, V>) : ConcurrentHashMap<String, V>(from) {
        var afterRemove: (() -> Unit)? = null
        var afterGet: (() -> Unit)? = null
        var beforePut: (() -> Unit)? = null
        var afterPut: (() -> Unit)? = null

        override fun remove(key: String, value: V): Boolean = super.remove(key, value).also { afterRemove?.let { action -> afterRemove = null; action() } }
        override fun get(key: String): V? = super.get(key).also { afterGet?.let { action -> afterGet = null; action() } }
        override fun put(key: String, value: V): V? {
            beforePut?.let { action -> beforePut = null; action() }
            return super.put(key, value).also { afterPut?.let { action -> afterPut = null; action() } }
        }
    }

    private fun LiveGoatCoreClientRuntime.replace(field: String, map: ConcurrentHashMap<String, *>) =
        LiveGoatCoreClientRuntime::class.java.getDeclaredField(field).apply { isAccessible = true }.set(this, map)

    private companion object {
        const val NEXT = "second"
    }
}
