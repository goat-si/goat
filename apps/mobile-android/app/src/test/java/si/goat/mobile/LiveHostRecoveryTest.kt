package si.goat.mobile

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveHostRecoveryTest {
    private class Store : SecureSecretStore {
        var active = "a"
        var save = true
        var problem: Exception? = null
        override fun contains(key: String) = getString(key) != null
        override fun remove(key: String) = true
        override fun putString(key: String, value: String): Boolean {
            if (key == CutoverPairedMachineStore.KEY_ACTIVE_HOST_ID && save) active = value
            return save
        }
        override fun getString(key: String): String? = when (key) {
            CutoverPairedMachineStore.KEY_PAIRED_HOSTS -> """
                [{"environmentId":"a","label":"Alpha","nodeId":"a","remoteNoisePubB64":"A"},
                 {"environmentId":"b","label":"Beta","nodeId":"b","remoteNoisePubB64":"B","phoneKeyRef":"goat.pen.key.test"}]
            """
            CutoverPairedMachineStore.KEY_ACTIVE_HOST_ID -> active
            "goat.pen.key.test" -> problem?.let { throw it } ?: "migrated"
            else -> "native"
        }
    }

    @Test fun switchingReportsFailedSaveAndDoesNotClaimItChanged() = runTest {
        val store = Store()
        val client = LiveGoatCoreClient(PenChannel.DEV, FakeNativeClientBridge(), store, UnconfinedTestDispatcher(testScheduler))
        store.save = false
        assertTrue(client.switchActiveHost("b") is CoreActionResult.Unavailable)
        assertEquals("a", store.active)
        assertEquals("a", client.workspace.value.hosts.single { it.isActive }.id)
    }

    @Test fun failedDialIsNotAnAcceptedSwitchAndDoesNotLeakErrors() = runTest {
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, Store(), UnconfinedTestDispatcher(testScheduler))
        bridge.openManagedSocketError = IllegalStateException("private-detail")
        try {
            val result = client.switchActiveHost("b")
            assertTrue(result is CoreActionResult.Unavailable)
            assertFalse(result.toString().contains("private-detail"))
        } finally {
            client.disconnectHost("b")
        }
    }

    @Test fun keyReadFailureAndCancellationStayDistinct() = runTest {
        val store = Store().apply { problem = IllegalStateException("private-detail") }
        val logs = mutableListOf<String>()
        GoatCoreLog.testSink = { _, text -> logs.add(text) }
        try {
            val client = LiveGoatCoreClient(PenChannel.DEV, FakeNativeClientBridge(), store, UnconfinedTestDispatcher(testScheduler))
            assertFalse(logs.any { "private-detail" in it })
            assertTrue(client.switchActiveHost("b") is CoreActionResult.Unavailable)
            val cancelled = CancellationException()
            store.problem = cancelled
            try {
                client.reconnectActiveHost()
                fail("Cancellation must propagate")
            } catch (error: CancellationException) {
                assertSame(cancelled, error)
            }
        } finally {
            GoatCoreLog.testSink = null
        }
    }

    @Test fun backgroundDropWaitsForActivationAndLateOldGenerationCannotAttach() = runTest {
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, Store(), UnconfinedTestDispatcher(testScheduler))
        val old = bridge.openedManagedSockets.first().second.socketId
        client.didEnterBackground()
        bridge.emitCloseDetail("a", old, 1006, "drop", null)
        client.onNetworkAvailable()
        runCurrent()
        assertFalse(client.hasPendingReconnectTimer("a"))
        assertEquals(2, bridge.openedManagedSockets.size)
        client.didBecomeActive()
        runCurrent()
        assertEquals(4, bridge.openedManagedSockets.size)
        bridge.emitCloseDetail("a", old, 4401, "superseded", "unlisted")
        assertFalse(client.workspace.value.hosts.single { it.id == "a" }.authExpired)
        bridge.emitChange(NativeClientChange(kind = NativeChangeKind.SOCKET_STATE_CHANGED,
            environmentId = "a", socketId = old, connected = true, revision = 1L))
        runCurrent()
        assertFalse(client.workspace.value.hosts.single { it.id == "a" }.isOnline)
    }

    @Test fun lateConnectedAfterDisconnectCannotEnableAutomaticRetry() = runTest {
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, Store(), UnconfinedTestDispatcher(testScheduler))
        val id = bridge.openedManagedSockets.first().second.socketId
        val connected = NativeClientChange(kind = NativeChangeKind.SOCKET_STATE_CHANGED,
            environmentId = "a", socketId = id, connected = true, revision = 1L)
        bridge.rpcResponder = { true to "{}" }
        bridge.emitChange(connected)
        runCurrent()
        client.disconnectHost("a")
        bridge.emitChange(connected.copy(revision = 2L))
        client.onNetworkAvailable()
        runCurrent()
        assertFalse(client.workspace.value.hosts.single { it.id == "a" }.isOnline)
        assertEquals(1, bridge.openedManagedSockets.count { it.first == "a" })
    }
}
