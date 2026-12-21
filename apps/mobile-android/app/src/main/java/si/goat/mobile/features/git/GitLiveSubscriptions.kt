package si.goat.mobile.features.git

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.navigation.LocalWorkspacePaneVisible

/** Live push event for `subscribe_vcs_branch` (`host_frame/vcs_branch_changed.json`). */
data class VcsBranchChangedEvent(
    val subId: String,
    val cwd: String,
    val refName: String?,
    val isRepo: Boolean,
)

/** Live push event for `subscribe_workspace` (`host_frame/workspace_watching.json`). */
data class WorkspaceWatchingEvent(
    val subId: String,
    val directories: List<String>,
    val failed: List<String>,
)

/** Live push event for `subscribe_workspace` (`host_frame/workspace_changed.json` & `workspace_changed_overflow.json`). */
data class WorkspaceChangedEvent(
    val subId: String,
    val directories: List<String>,
    val overflow: Boolean,
)

/** Decodes canonical Git/Workspace live subscription push frames from the host. */
object GitLiveSubscriptionDecoder {

    fun decodeVcsBranchChanged(frame: JSONObject): VcsBranchChangedEvent? {
        if (frame.optString("type") != "vcs_branch_changed") return null
        val cwd = frame.optString("cwd").trim()
        if (cwd.isEmpty()) return null
        val refName = if (frame.isNull("refName")) null else frame.optString("refName").trim().ifEmpty { null }
        return VcsBranchChangedEvent(
            subId = frame.optString("subId"),
            cwd = cwd,
            refName = refName,
            isRepo = frame.optBoolean("isRepo", true),
        )
    }

    fun decodeWorkspaceWatching(frame: JSONObject): WorkspaceWatchingEvent? {
        if (frame.optString("type") != "workspace_watching") return null
        return WorkspaceWatchingEvent(
            subId = frame.optString("subId"),
            directories = frame.optJSONArray("directories").toStringList(),
            failed = frame.optJSONArray("failed").toStringList(),
        )
    }

    fun decodeWorkspaceChanged(frame: JSONObject): WorkspaceChangedEvent? {
        if (frame.optString("type") != "workspace_changed") return null
        return WorkspaceChangedEvent(
            subId = frame.optString("subId"),
            directories = frame.optJSONArray("directories").toStringList(),
            overflow = frame.optBoolean("overflow", false),
        )
    }

    private fun JSONArray?.toStringList(): List<String> {
        if (this == null) return emptyList()
        return buildList(length()) {
            for (i in 0 until length()) {
                if (!isNull(i)) add(optString(i, ""))
            }
        }
    }
}

/** Reactive store holding the latest decoded VCS branch and workspace watch push frames per subscription key. */
object GitLiveSubscriptionStore {
    private val _branchesByCwd = MutableStateFlow<Map<String, VcsBranchChangedEvent>>(emptyMap())
    val branchesByCwd: StateFlow<Map<String, VcsBranchChangedEvent>> = _branchesByCwd.asStateFlow()

    private val _workspaceChangesBySubId = MutableStateFlow<Map<String, WorkspaceChangedEvent>>(emptyMap())
    val workspaceChangesBySubId: StateFlow<Map<String, WorkspaceChangedEvent>> = _workspaceChangesBySubId.asStateFlow()

    fun acceptFrame(frame: JSONObject): Boolean {
        GitLiveSubscriptionDecoder.decodeVcsBranchChanged(frame)?.let { event ->
            _branchesByCwd.update { it + (event.cwd to event) }
            return true
        }
        GitLiveSubscriptionDecoder.decodeWorkspaceChanged(frame)?.let { event ->
            _workspaceChangesBySubId.update { it + (event.subId to event) }
            return true
        }
        return GitLiveSubscriptionDecoder.decodeWorkspaceWatching(frame) != null
    }

    internal fun resetForTesting() {
        _branchesByCwd.value = emptyMap()
        _workspaceChangesBySubId.value = emptyMap()
    }
}

/**
 * Lifecycle-bound host subscription controller for `subscribe_vcs_branch` and `subscribe_workspace`.
 * Calling [stop] immediately unsubscribes both topics so hidden or backgrounded Git sheets never spin CPU.
 */
internal class GitLiveSubscriptionController {
    private data class BindingKey(val environmentId: String, val cwd: String, val threadId: String?)

    private var activeKey: BindingKey? = null
    private var activeRpc: LiveViewHostRpc? = null
    private val activeSubs = mutableListOf<Pair<String, String>>()
    private var workspaceSubId: String? = null

    val isRunning: Boolean get() = activeKey != null && activeSubs.isNotEmpty()
    val activeSubIds: Set<String> get() = activeSubs.mapTo(LinkedHashSet()) { it.second }
    val activeWorkspaceSubId: String? get() = workspaceSubId

    fun start(
        liveRpc: LiveViewHostRpc?,
        environmentId: String,
        cwd: String?,
        threadId: String?,
        machineRef: JSONObject? = null,
    ) {
        val cleanEnv = environmentId.trim()
        val cleanCwd = cwd?.trim().orEmpty()
        val cleanThread = threadId?.trim()?.takeIf { it.isNotEmpty() }
        if (liveRpc == null || cleanEnv.isEmpty() || cleanCwd.isEmpty()) {
            stop()
            return
        }
        val machineKey = machineRef?.optString("nodeId").orEmpty()
        val nextKey = BindingKey("$cleanEnv::$machineKey", cleanCwd, cleanThread)
        if (activeKey == nextKey && activeRpc === liveRpc) return
        stop()

        val hash = cleanCwd.hashCode().toUInt().toString(16)
        val branchParams = JSONObject().put("cwd", cleanCwd).apply {
            cleanThread?.let { put("threadId", it) }
            machineRef?.let { put("machine", JSONObject(it.toString())) }
        }
        val workspaceParams = JSONObject()
            .put("cwd", cleanCwd)
            .put("directories", JSONArray().put(""))
            .apply {
                cleanThread?.let { put("threadId", it) }
                machineRef?.let { put("machine", JSONObject(it.toString())) }
            }

        liveRpc.subscribeLiveViewTopicWithId(
            scopeId = "vcs-branch:${machineKey.ifBlank { cleanEnv }}:$hash",
            environmentId = cleanEnv,
            topic = TOPIC_SUBSCRIBE_VCS_BRANCH,
            params = branchParams,
        )?.let { subId -> activeSubs += cleanEnv to subId }

        liveRpc.subscribeLiveViewTopicWithId(
            scopeId = "workspace:${machineKey.ifBlank { cleanEnv }}:$hash",
            environmentId = cleanEnv,
            topic = TOPIC_SUBSCRIBE_WORKSPACE,
            params = workspaceParams,
        )?.let { subId ->
            activeSubs += cleanEnv to subId
            workspaceSubId = subId
        }

        if (activeSubs.isNotEmpty()) {
            activeRpc = liveRpc
            activeKey = nextKey
        }
    }

    fun stop() {
        val rpc = activeRpc
        if (rpc != null) {
            for ((envId, subId) in activeSubs) {
                runCatching { rpc.unsubscribeLiveViewTopic(envId, subId) }
            }
        }
        activeSubs.clear()
        workspaceSubId = null
        activeRpc = null
        activeKey = null
    }

    companion object {
        const val TOPIC_SUBSCRIBE_VCS_BRANCH = "subscribe_vcs_branch"
        const val TOPIC_SUBSCRIBE_WORKSPACE = "subscribe_workspace"
    }
}

/**
 * Binds [GitLiveSubscriptionController] and notifies [onActiveChanged] strictly while the screen is
 * both in a visible pane and at least [Lifecycle.State.STARTED].
 */
@Composable
internal fun BindGitLiveSubscriptions(
    coreClient: GoatCoreClient,
    environmentId: String,
    cwd: String?,
    threadId: String?,
    active: Boolean = true,
    onActiveChanged: (Boolean) -> Unit = {},
    onWorkspaceSubIdChanged: (String?) -> Unit = {},
) {
    val lifecycleOwner = LocalLifecycleOwner.current
    val paneVisible = LocalWorkspacePaneVisible.current
    var lifecycleStarted by remember(lifecycleOwner) {
        mutableStateOf(lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED))
    }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { owner, _ ->
            lifecycleStarted = owner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    val effectiveActive = active && paneVisible && lifecycleStarted
    val controller = remember { GitLiveSubscriptionController() }
    val latestOnActiveChanged by rememberUpdatedState(onActiveChanged)
    val latestOnWorkspaceSubIdChanged by rememberUpdatedState(onWorkspaceSubIdChanged)
    val liveRpc = coreClient as? LiveViewHostRpc

    LaunchedEffect(controller, coreClient, liveRpc, environmentId, cwd, threadId, effectiveActive) {
        if (effectiveActive && !cwd.isNullOrBlank()) {
            val (transportEnv, machineRef) = resolveGitSubscriptionRoute(coreClient, environmentId)
            controller.start(liveRpc, transportEnv, cwd, threadId, machineRef)
            latestOnWorkspaceSubIdChanged(controller.activeWorkspaceSubId)
        } else {
            controller.stop()
            latestOnWorkspaceSubIdChanged(null)
        }
        latestOnActiveChanged(effectiveActive)
    }

    DisposableEffect(controller) {
        onDispose {
            controller.stop()
            latestOnWorkspaceSubIdChanged(null)
            latestOnActiveChanged(false)
        }
    }
}

internal fun resolveGitSubscriptionRoute(
    coreClient: GoatCoreClient,
    targetEnvId: String,
): Pair<String, JSONObject?> {
    val target = targetEnvId.trim()
    if (target.isEmpty()) return "" to null
    val catalogEnv = coreClient.newTaskCatalog.value.environments.firstOrNull { it.environmentId == target }
    val fleet = catalogEnv?.fleet
    if (fleet != null && fleet.transportEnvironmentId.isNotBlank() && fleet.transportEnvironmentId != target) {
        return fleet.transportEnvironmentId to JSONObject()
            .put("nodeId", target)
            .put("name", catalogEnv.label.ifBlank { target })
    }
    val remoteMachines = (coreClient as? GoatRemoteMachinesSource)?.remoteMachines?.value.orEmpty()
    val peerName = remoteMachines[target]
    if (!peerName.isNullOrBlank()) {
        val hub = (coreClient as? FleetHubClient)?.fleetHubId?.value
            ?.takeIf { it.isNotBlank() && it != target && it !in remoteMachines }
            ?: coreClient.workspace.value.hosts.firstOrNull { it.isActive && it.id != target && it.id !in remoteMachines }?.id
            ?: coreClient.workspace.value.hosts.firstOrNull { it.isOnline && it.id != target && it.id !in remoteMachines }?.id
        if (!hub.isNullOrBlank()) {
            return hub to JSONObject().put("nodeId", target).put("name", peerName)
        }
    }
    return target to null
}
