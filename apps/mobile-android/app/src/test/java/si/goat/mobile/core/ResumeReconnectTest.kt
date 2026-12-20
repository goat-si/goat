package si.goat.mobile.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PersistedPairedHost

class ResumeReconnectTest {
    @Test fun wakeSupersedesAPendingDialAndSkipsRevokedAndDisconnectedHosts() {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        val hosts = listOf("pending", "online", "revoked", "stopped").map {
            PersistedPairedHost(it, it, it, "", "", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)
        }
        val dials = mutableListOf<String>()
        val reconnect = LiveGoatCoreClientReconnect(
            scope, { id -> hosts.find { it.environmentId == id } }, { hosts },
            { it == "online" }, { it == "pending" }, { dials.add(it.environmentId) },
        )
        try {
            reconnect.markRevoked("revoked")
            reconnect.markUserDisconnected("stopped")
            reconnect.setForeground(false)
            reconnect.retryOfflineHostsImmediately("network")
            assertEquals(emptyList<String>(), dials)
            reconnect.setForeground(true)
            reconnect.retryOfflineHostsImmediately("network")
            assertEquals(listOf("pending"), dials)
        } finally {
            scope.cancel()
        }
    }

    @Test fun disconnectWhileWaitingForDialLockStopsTheQueuedRetry() {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        val host = PersistedPairedHost("a", "A", "a", "", "", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)
        lateinit var reconnect: LiveGoatCoreClientReconnect
        val lock = Any()
        var waiting = true
        var dials = 0
        reconnect = LiveGoatCoreClientReconnect(scope, { host }, { listOf(host) },
            { false }, { false }, { dials++ }, dialLock = {
                if (waiting) {
                    waiting = false
                    reconnect.markUserDisconnected(it)
                }
                lock
            })
        try {
            reconnect.retryOfflineHostsImmediately("foreground")
            assertEquals(0, dials)
        } finally {
            scope.cancel()
        }
    }
}
