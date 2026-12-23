package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.resolveLiveThreadRuntime

/**
 * Pull to refresh for one thread. A computer that restarted can leave a connection that still looks open, so a refresh
 * asks the computer for an answer first. Without one the old connection is closed and a new one is dialled at once,
 * past any retry delay, and the thread is subscribed again.
 */
internal class ThreadRefresher(
    private val coreClient: GoatCoreClient,
    private val threadKey: String,
    private val answerTimeoutMs: Long = 4_000L,
    private val connectTimeoutMs: Long = 15_000L,
    private val syncTimeoutMs: Long = 10_000L,
    private val stillTrying: (computer: String) -> String = { "Still trying to reach $it." },
) {
    /** Accepted once the thread was asked for again; anything else says why it could not be. */
    suspend fun refresh(): CoreActionResult {
        val scoped = HostScopedThreadId.parse(threadKey)
        val (transport, _) = ThreadRequestWireParser.resolveFleetTransportAndMachine(coreClient, scoped.environmentId)
        val hubId = transport ?: coreClient.workspace.value.hosts.firstOrNull { it.isActive }?.id
            ?: return coreClient.reconnectActiveHost()
        if (!isOnline(hubId) || !answers(hubId, scoped.threadId)) {
            reconnect(hubId)?.let { return it }
        }
        subscribeAgain(scoped)
        withTimeoutOrNull(syncTimeoutMs) { ThreadSyncStore.observe(threadKey).first { !it } }
        return CoreActionResult.Accepted
    }

    private fun isOnline(hostId: String): Boolean =
        coreClient.workspace.value.hosts.firstOrNull { it.id == hostId }?.isOnline == true

    /**
     * Any answer, a refusal too, proves the connection works. So does any other frame since the question: on a slow link the
     * answer waits behind them, and closing the connection would throw them all away. Silence and a send that cannot leave do
     * not. A full request queue counts as silence: on a dead connection nothing leaves it. The question names no other machine,
     * because one that is slow must not cost the working connection to the computer in between.
     */
    private suspend fun answers(hostId: String, rawThreadId: String): Boolean {
        val rpc = coreClient as? LiveViewHostRpc ?: return true
        val params = JSONObject().put("threadId", rawThreadId).put("before", MAX_WIRE_INTEGER).put("limit", 1)
        val runtime = resolveLiveThreadRuntime(coreClient)
        val lastFrame = runtime?.lastInboundFrameMsByEnv?.get(hostId)
        val result = withTimeoutOrNull(answerTimeoutMs) { rpc.performLiveViewRpc(hostId, "read_page", params, null) }
        if (result != null && !(result is CoreValueResult.Failure && result.isUnavailable)) return true
        return runtime != null && runtime.lastInboundFrameMsByEnv[hostId] != lastFrame && runtime.isDirectlyConnected(hostId)
    }

    private suspend fun reconnect(hostId: String): CoreActionResult? {
        // Closing first matters: a dial is skipped while the dead connection still counts as attached.
        if (isOnline(hostId)) closeDeadConnection(hostId)
        val dialled = coreClient.reconnectNewTaskEnvironment(hostId)
        if (dialled != CoreActionResult.Accepted) return dialled
        val connected = withTimeoutOrNull(connectTimeoutMs) {
            coreClient.workspace.first { workspace -> workspace.hosts.any { it.id == hostId && it.isOnline } }
        }
        if (connected != null) return null
        val name = coreClient.workspace.value.hosts.firstOrNull { it.id == hostId }?.name ?: "the computer"
        return CoreActionResult.Unavailable(stillTrying(name))
    }

    /**
     * Closes the connection the way a redial does, which keeps every screen's subscriptions for the next connection.
     * `disconnectHost` is the person's own Disconnect: it drops them and stops reconnecting.
     */
    private suspend fun closeDeadConnection(hostId: String) {
        val runtime = resolveLiveThreadRuntime(coreClient)
        if (runtime == null) coreClient.disconnectHost(hostId)
        else LiveGoatCoreClientRuntimeSocketLifecycle.teardownForRedial(runtime, hostId, "thread_refresh")
    }

    private fun subscribeAgain(scoped: HostScopedThreadId) {
        (coreClient as? ClientPresenceClient)?.takeIf { scoped.environmentId.isNotBlank() }?.let { presence ->
            presence.clearActiveThreadPresence(scoped.environmentId, scoped.threadId)
            presence.setActiveThreadPresence(scoped.environmentId, scoped.threadId)
        }
        coreClient.observeThread(threadKey)
    }

    private companion object {
        const val MAX_WIRE_INTEGER = 9_007_199_254_740_991L
    }
}
