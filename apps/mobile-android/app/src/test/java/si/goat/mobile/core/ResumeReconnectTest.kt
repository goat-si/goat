package si.goat.mobile.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import org.junit.Assert.assertEquals
import org.junit.Test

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
}
