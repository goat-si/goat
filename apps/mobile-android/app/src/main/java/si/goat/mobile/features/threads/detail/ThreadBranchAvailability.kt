package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** What a paired computer says about rewinding and switching branches. An older one leaves both out. */
internal data class ThreadBranchHostSupport(
    /** `host_status.conversationBranching`: for its own threads. */
    val ownThreads: Boolean = false,
    /** `host_status.remoteConversationBranching`: for threads it relays, and for restoring files from a phone. */
    val relayedThreadsAndFiles: Boolean = false,
)

/**
 * The latest answer of each paired computer. The status can arrive before or long after a thread opens, and again after a
 * reconnect, so the thread screen observes this and never reads it once.
 */
internal object ThreadBranchHostStore {
    private val _support = MutableStateFlow<Map<String, ThreadBranchHostSupport>>(emptyMap())
    val support: StateFlow<Map<String, ThreadBranchHostSupport>> = _support.asStateFlow()
    private val listener: (String, JSONObject) -> Unit = { environmentId, frame ->
        // A status about another machine says nothing about the computer that relayed it.
        if (frame.optString("type") == "host_status" && frame.isNull("machine")) {
            val support = ThreadBranchHostSupport(
                ownThreads = frame.opt("conversationBranching") == true,
                relayedThreadsAndFiles = frame.opt("remoteConversationBranching") == true,
            )
            _support.update { it + (environmentId to support) }
        }
    }

    /** The bus keeps one copy of the same listener, so every screen may attach. */
    fun attach() {
        HostLiveFeatureFrameBus.register(listener)
    }

    fun clearForTests() {
        _support.value = emptyMap()
    }
}

/** The paired computer that answers for a thread. [isRelayed] when it passes requests on to the thread's own machine. */
internal data class ThreadBranchRoute(val hostEnvironmentId: String, val isRelayed: Boolean, val isOnline: Boolean)

internal data class ThreadBranchAvailability(val canBranch: Boolean = false, val canRestoreFiles: Boolean = false)

internal object ThreadBranchAvailabilityResolver {
    fun route(environmentId: String, workspace: WorkspaceSnapshot, catalog: NewTaskCatalog): ThreadBranchRoute? {
        val target = environmentId.trim().ifEmpty { return null }
        val hub = catalog.environments.firstOrNull { it.environmentId == target }?.fleet?.transportEnvironmentId
            ?.takeIf { it.isNotBlank() && it != target }
        fun isOnline(id: String) = workspace.hosts.any { it.id == id && it.isOnline }
        return ThreadBranchRoute(
            hostEnvironmentId = hub ?: target, isRelayed = hub != null,
            isOnline = !workspace.isOffline && isOnline(target) && (hub == null || isOnline(hub)),
        )
    }

    /** Unknown, absent and false all mean no: phone_policy.rs refuses what a computer did not announce. */
    fun resolve(route: ThreadBranchRoute?, support: Map<String, ThreadBranchHostSupport>): ThreadBranchAvailability {
        val answer = route?.takeIf { it.isOnline }?.let { support[it.hostEnvironmentId] } ?: return ThreadBranchAvailability()
        val canBranch = if (route.isRelayed) answer.relayedThreadsAndFiles else answer.ownThreads
        return ThreadBranchAvailability(canBranch, canRestoreFiles = canBranch && answer.relayedThreadsAndFiles)
    }

    private fun routes(coreClient: GoatCoreClient, environmentId: String): Flow<ThreadBranchRoute?> =
        combine(coreClient.workspace, coreClient.newTaskCatalog) { workspace, catalog -> route(environmentId, workspace, catalog) }
            .distinctUntilChanged()

    fun observe(coreClient: GoatCoreClient, environmentId: String): Flow<ThreadBranchAvailability> =
        combine(routes(coreClient, environmentId), ThreadBranchHostStore.support, ::resolve).distinctUntilChanged()

    /**
     * The status subscription of a connection answers once when it opens, which can be before this store listened. A
     * computer that has said nothing is asked again, and its later statuses arrive on the connection's own subscription.
     */
    suspend fun askWhileUnknown(coreClient: GoatCoreClient, environmentId: String) {
        val rpc = coreClient as? LiveViewHostRpc ?: return
        routes(coreClient, environmentId).map { route -> route?.takeIf { it.isOnline }?.hostEnvironmentId }.distinctUntilChanged()
            .collectLatest { host ->
                if (host == null || host in ThreadBranchHostStore.support.value) return@collectLatest
                val subId = rpc.subscribeLiveViewTopicWithId("thread-branching:$host", host, LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS, null)
                try {
                    ThreadBranchHostStore.support.first { host in it }
                } finally {
                    subId?.let { rpc.unsubscribeLiveViewTopic(host, it) }
                }
            }
    }
}
