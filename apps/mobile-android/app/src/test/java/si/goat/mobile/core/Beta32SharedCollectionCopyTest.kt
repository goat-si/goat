package si.goat.mobile.core

import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PersistedPairedHost

/** The only machine is removed while a background job copies the list of machines. */
class Beta32SharedCollectionCopyTest {
    /** Says that it holds one element, and has none left when it is read. */
    private class LastElementGone<T> : AbstractMutableSet<T>() {
        override val size: Int get() = 1
        override fun add(element: T): Boolean = false
        override fun iterator(): MutableIterator<T> = mutableListOf<T>().iterator()
    }

    private class LastEntryGoneMap : ConcurrentHashMap<String, Any>() {
        override val entries: MutableSet<MutableMap.MutableEntry<String, Any>> get() = LastElementGone()
    }

    @Test fun aCopyOfWhatIsGoneIsEmpty() {
        // What the app did before.
        assertThrows(NoSuchElementException::class.java) { LastElementGone<String>().toList() }
        assertEquals(emptyList<String>(), LastElementGone<String>().copyWhileShared())
    }

    @Test fun aCopyHoldsEveryElementAndNoLaterChange() {
        val machines = ConcurrentHashMap(mapOf("a" to 1, "b" to 2))
        val copy = machines.keys.copyWhileShared()
        machines.clear()
        assertEquals(setOf("a", "b"), copy.toSet())
    }

    @Test fun theKeepaliveJobSurvivesTheRemovalOfTheOnlyMachine() {
        val errors = CopyOnWriteArrayList<Throwable>()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + CoroutineExceptionHandler { _, e -> errors += e })
        val host = PersistedPairedHost("a", "A", "a", "", "", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)
        val reconnect = LiveGoatCoreClientReconnect(scope, { host }, { listOf(host) }, { true }, { false }, {})
        LiveGoatCoreClientReconnect::class.java.getDeclaredField("socketMonitors").apply { isAccessible = true }
            .set(reconnect, LastEntryGoneMap())
        try {
            reconnect.registerKeepaliveMonitor(
                LiveGoatCoreClientReconnect.SocketMonitor(
                    environmentId = "a", isDirectLan = true, isSameSocketConnected = { true }, lastInboundMsProvider = { 0L },
                    onSendKeepalivePing = { null }, onPongReceived = {}, onKeepaliveTimeout = {}, onKeepaliveSendFailed = {},
                    onDirectEvicted = {},
                ),
            )
            assertEquals(emptyList<Throwable>(), errors)
        } finally {
            scope.cancel()
        }
    }
}
