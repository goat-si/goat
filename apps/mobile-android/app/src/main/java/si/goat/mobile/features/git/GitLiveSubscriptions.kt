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
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.flow.updateAndGet
import java.net.URLDecoder
import java.util.concurrent.atomic.AtomicLong
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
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
    val environmentId: String = "",
    val machineNodeId: String? = null,
)

/** A frame of one `subscribe_workspace` subscription. */
sealed interface WorkspaceFrame {
    val subId: String
}

/** Live push event for `subscribe_workspace` (`host_frame/workspace_watching.json`). */
data class WorkspaceWatchingEvent(
    override val subId: String,
    val directories: List<String>,
    val failed: List<String>,
    val environmentId: String = "",
) : WorkspaceFrame

/** Live push event for `subscribe_workspace` (`host_frame/workspace_changed.json` & `workspace_changed_overflow.json`). */
data class WorkspaceChangedEvent(
    override val subId: String,
    val directories: List<String>,
    val overflow: Boolean,
    val environmentId: String = "",
) : WorkspaceFrame

/** Live push event for `subscribe_vcs_status` (`HostFrame::VcsStatusChanged`). */
data class VcsStatusChangedEvent(
    val subId: String,
    val cwd: String,
    val revision: Long,
    val updateKind: String?,
    val statusJson: JSONObject?,
    val machineNodeId: String? = null,
    val environmentId: String = "",
)

/** Live push event for `HostFrame::GitActionProgress`. */
data class GitActionProgressEvent(
    val reqId: String,
    val cwd: String,
    val action: String,
    val eventJson: JSONObject?,
    val machineNodeId: String? = null,
    val environmentId: String = "",
)

/** Decodes canonical Git/Workspace live subscription push frames from the host. */
object GitLiveSubscriptionDecoder {

    fun decodeVcsBranchChanged(frame: JSONObject, environmentId: String = ""): VcsBranchChangedEvent? {
        if (frame.optString("type") != "vcs_branch_changed") return null
        val cwd = frame.optString("cwd").trim()
        if (cwd.isEmpty()) return null
        val refName = if (frame.isNull("refName")) null else frame.optString("refName").trim().ifEmpty { null }
        val nodeId = frame.optJSONObject("machine")?.optString("nodeId")?.trim()?.ifEmpty { null }
        return VcsBranchChangedEvent(frame.optString("subId"), cwd, refName, frame.optBoolean("isRepo", true), environmentId.trim(), nodeId)
    }

    fun decodeWorkspaceWatching(frame: JSONObject, environmentId: String = ""): WorkspaceWatchingEvent? =
        if (frame.optString("type") != "workspace_watching") null else WorkspaceWatchingEvent(
            subId = frame.optString("subId"),
            directories = frame.optJSONArray("directories").toStringList(),
            failed = frame.optJSONArray("failed").toStringList(),
            environmentId = environmentId.trim(),
        )

    fun decodeWorkspaceChanged(frame: JSONObject, environmentId: String = ""): WorkspaceChangedEvent? =
        if (frame.optString("type") != "workspace_changed") null else WorkspaceChangedEvent(
            subId = frame.optString("subId"),
            directories = frame.optJSONArray("directories").toStringList(),
            overflow = frame.optBoolean("overflow", false),
            environmentId = environmentId.trim(),
        )

    fun decodeVcsStatusChanged(frame: JSONObject, environmentId: String = ""): VcsStatusChangedEvent? {
        if (frame.optString("type") != "vcs_status_changed") return null
        val cwd = frame.optString("cwd").trim()
        if (cwd.isEmpty()) return null
        return VcsStatusChangedEvent(
            subId = frame.optString("subId"),
            cwd = cwd,
            revision = frame.optLong("revision", 0L),
            updateKind = if (frame.isNull("updateKind")) null else frame.optString("updateKind").trim().ifEmpty { null },
            statusJson = frame.optJSONObject("status"),
            machineNodeId = frame.optJSONObject("machine")?.optString("nodeId")?.trim()?.ifEmpty { null },
            environmentId = environmentId.trim(),
        )
    }

    fun decodeGitActionProgress(frame: JSONObject, environmentId: String = ""): GitActionProgressEvent? {
        if (frame.optString("type") != "git_action_progress") return null
        val reqId = frame.optString("reqId").trim()
        val cwd = frame.optString("cwd").trim()
        if (reqId.isEmpty() && cwd.isEmpty()) return null
        return GitActionProgressEvent(
            reqId = reqId,
            cwd = cwd,
            action = frame.optString("action").trim(),
            eventJson = frame.optJSONObject("event"),
            machineNodeId = frame.optJSONObject("machine")?.optString("nodeId")?.trim()?.ifEmpty { null },
            environmentId = environmentId.trim(),
        )
    }

    private fun JSONArray?.toStringList(): List<String> =
        if (this == null) emptyList() else buildList(length()) {
            for (i in 0 until length()) if (!isNull(i)) add(optString(i, ""))
        }
}

/** Reactive store holding the latest decoded VCS branch, status, action progress, and workspace watch push frames. */
object GitLiveSubscriptionStore {
    private const val MAX_PROGRESS_PER_ENV = 64

    private val _branchesByScopedCwd = MutableStateFlow<Map<String, VcsBranchChangedEvent>>(emptyMap())
    private val _branchesByCwd = MutableStateFlow<Map<String, VcsBranchChangedEvent>>(emptyMap())
    val branchesByCwd: StateFlow<Map<String, VcsBranchChangedEvent>> = _branchesByCwd.asStateFlow()

    private val _workspaceChangesBySubId = MutableStateFlow<Map<String, WorkspaceChangedEvent>>(emptyMap())
    val workspaceChangesBySubId: StateFlow<Map<String, WorkspaceChangedEvent>> = _workspaceChangesBySubId.asStateFlow()

    private val _workspaceWatchingBySubId = MutableStateFlow<Map<String, WorkspaceWatchingEvent>>(emptyMap())
    val workspaceWatchingBySubId: StateFlow<Map<String, WorkspaceWatchingEvent>> = _workspaceWatchingBySubId.asStateFlow()

    /** Every workspace frame in order: the maps above keep only the last, and the same folder can change twice. */
    private val _workspaceFrames = MutableSharedFlow<WorkspaceFrame>(extraBufferCapacity = 256, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val workspaceFrames: SharedFlow<WorkspaceFrame> = _workspaceFrames.asSharedFlow()

    private val _vcsStatusByScopedCwd = MutableStateFlow<Map<String, VcsStatusChangedEvent>>(emptyMap())
    val vcsStatusByScopedCwd: StateFlow<Map<String, VcsStatusChangedEvent>> = _vcsStatusByScopedCwd.asStateFlow()

    private val _vcsStatusByCwd = MutableStateFlow<Map<String, VcsStatusChangedEvent>>(emptyMap())
    val vcsStatusByCwd: StateFlow<Map<String, VcsStatusChangedEvent>> = _vcsStatusByCwd.asStateFlow()

    private val _gitActionProgressByReqId = MutableStateFlow<Map<String, GitActionProgressEvent>>(emptyMap())
    val gitActionProgressByReqId: StateFlow<Map<String, GitActionProgressEvent>> = _gitActionProgressByReqId.asStateFlow()

    /** Every progress event in order: a phase and its hook can start within one frame. */
    private val _gitActionProgress = MutableSharedFlow<GitActionProgressEvent>(extraBufferCapacity = 256, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val gitActionProgress: SharedFlow<GitActionProgressEvent> = _gitActionProgress.asSharedFlow()

    private fun scopedCwdKey(environmentId: String, machineNodeId: String?, cwd: String): String =
        "${machineNodeId?.trim()?.ifEmpty { null } ?: environmentId.trim()}::$cwd"

    fun acceptFrame(frame: JSONObject, environmentId: String = ""): Boolean {
        val cleanEnv = environmentId.trim()
        GitLiveSubscriptionDecoder.decodeVcsBranchChanged(frame, cleanEnv)?.let { event ->
            val key = scopedCwdKey(cleanEnv, event.machineNodeId, event.cwd)
            _branchesByScopedCwd.update { it + (key to event) }
            _branchesByCwd.update { it + (event.cwd to event) }
            return true
        }
        GitLiveSubscriptionDecoder.decodeWorkspaceChanged(frame, cleanEnv)?.let { event ->
            _workspaceChangesBySubId.update { it + (event.subId to event) }
            _workspaceFrames.tryEmit(event)
            return true
        }
        GitLiveSubscriptionDecoder.decodeWorkspaceWatching(frame, cleanEnv)?.let { event ->
            _workspaceWatchingBySubId.update { it + (event.subId to event) }
            _workspaceFrames.tryEmit(event)
            return true
        }
        GitLiveSubscriptionDecoder.decodeVcsStatusChanged(frame, cleanEnv)?.let { event ->
            val key = scopedCwdKey(cleanEnv, event.machineNodeId, event.cwd)
            var accepted = false
            _vcsStatusByScopedCwd.update { cur ->
                val prev = cur[key]
                // Revisions count within one host watch and start over with the next, so only the same one can be stale.
                if (prev != null && prev.subId == event.subId && prev.revision > event.revision) cur
                else {
                    accepted = true
                    cur + (key to event)
                }
            }
            if (accepted) _vcsStatusByCwd.update { it + (event.cwd to event) }
            return true
        }
        GitLiveSubscriptionDecoder.decodeGitActionProgress(frame, cleanEnv)?.let { event ->
            _gitActionProgress.tryEmit(event)
            val key = event.reqId.ifEmpty { scopedCwdKey(cleanEnv, event.machineNodeId, event.cwd) }
            _gitActionProgressByReqId.update { cur ->
                val next = LinkedHashMap<String, GitActionProgressEvent>(cur.size + 1)
                cur.forEach { (k, v) -> if (k != key) next[k] = v }
                next[key] = event
                var envCount = next.values.count { it.environmentId == cleanEnv }
                if (envCount > MAX_PROGRESS_PER_ENV) {
                    val iter = next.entries.iterator()
                    while (iter.hasNext() && envCount > MAX_PROGRESS_PER_ENV) {
                        if (iter.next().value.environmentId == cleanEnv) {
                            iter.remove()
                            envCount -= 1
                        }
                    }
                }
                next
            }
            return true
        }
        return false
    }

    fun clearEnvironment(environmentId: String) {
        val cleanEnv = environmentId.trim()
        if (cleanEnv.isEmpty()) return
        val remainingBranches = _branchesByScopedCwd.updateAndGet { cur ->
            cur.filterValues { it.environmentId != cleanEnv && it.machineNodeId != cleanEnv }
        }
        _branchesByCwd.value = remainingBranches.values.associateBy { it.cwd }
        _workspaceChangesBySubId.update { cur -> cur.filterValues { it.environmentId != cleanEnv } }
        _workspaceWatchingBySubId.update { cur -> cur.filterValues { it.environmentId != cleanEnv } }
        val remainingStatuses = _vcsStatusByScopedCwd.updateAndGet { cur ->
            cur.filterValues { it.environmentId != cleanEnv && it.machineNodeId != cleanEnv }
        }
        _vcsStatusByCwd.value = remainingStatuses.values.associateBy { it.cwd }
        _gitActionProgressByReqId.update { cur ->
            cur.filterValues { it.environmentId != cleanEnv && it.machineNodeId != cleanEnv }
        }
    }

    internal fun resetForTesting() {
        _branchesByScopedCwd.value = emptyMap()
        _branchesByCwd.value = emptyMap()
        _workspaceChangesBySubId.value = emptyMap()
        _workspaceWatchingBySubId.value = emptyMap()
        _vcsStatusByScopedCwd.value = emptyMap()
        _vcsStatusByCwd.value = emptyMap()
        _gitActionProgressByReqId.value = emptyMap()
    }
}

/**
 * Lifecycle-bound host subscription controller for `subscribe_vcs_branch`, `subscribe_workspace` and, for screens that
 * show the full status, `subscribe_vcs_status`. Calling [stop] immediately unsubscribes every topic so hidden or backgrounded Git sheets never spin CPU.
 */
internal class GitLiveSubscriptionController(
    /** The id a scope has now: a reconnect replays every topic under a new one. Null when the client cannot tell. */
    private val currentSubId: (environmentId: String, scopeId: String) -> String? = { _, _ -> null },
) {
    private data class ActiveSub(val environmentId: String, val scopeId: String, val firstSubId: String)

    private data class BindingKey(val environmentId: String, val cwd: String, val threadId: String?, val status: Boolean)

    private val instance = instances.incrementAndGet()
    private var activeKey: BindingKey? = null
    private var activeRpc: LiveViewHostRpc? = null
    private val activeSubs = mutableListOf<ActiveSub>()
    private var workspaceSub: ActiveSub? = null
    private var statusSub: ActiveSub? = null

    private val ActiveSub.id: String get() = currentSubId(environmentId, scopeId) ?: firstSubId

    val isRunning: Boolean get() = activeKey != null && activeSubs.isNotEmpty()
    val activeSubIds: Set<String> get() = activeSubs.mapTo(LinkedHashSet()) { it.id }
    val activeWorkspaceSubId: String? get() = workspaceSub?.id
    val activeStatusSubId: String? get() = statusSub?.id

    fun start(
        liveRpc: LiveViewHostRpc?,
        environmentId: String,
        cwd: String?,
        threadId: String?,
        machineRef: JSONObject? = null,
        includeStatus: Boolean = false,
    ) {
        val cleanEnv = environmentId.trim()
        val cleanCwd = cwd?.trim().orEmpty()
        val cleanThread = threadId?.trim()?.takeIf { it.isNotEmpty() }
        if (liveRpc == null || cleanEnv.isEmpty() || cleanCwd.isEmpty()) {
            stop()
            return
        }
        val machineKey = machineRef?.optString("nodeId").orEmpty()
        val nextKey = BindingKey("$cleanEnv::$machineKey", cleanCwd, cleanThread, includeStatus)
        if (activeKey == nextKey && activeRpc === liveRpc) return
        stop()

        val hash = cleanCwd.hashCode().toUInt().toString(16)
        // Two Git sheets can watch one folder; each needs its own scope, or one would end the other's watch.
        val scopeSuffix = "${machineKey.ifBlank { cleanEnv }}:$hash:$instance"
        fun baseParams() = JSONObject().put("cwd", cleanCwd).apply {
            cleanThread?.let { put("threadId", it) }
            machineRef?.let { put("machine", JSONObject(it.toString())) }
        }
        fun subscribe(scopeId: String, topic: String, params: JSONObject): ActiveSub? =
            liveRpc.subscribeLiveViewTopicWithId(scopeId, cleanEnv, topic, params)
                ?.let { ActiveSub(cleanEnv, scopeId, it) }
                ?.also(activeSubs::add)

        subscribe("vcs-branch:$scopeSuffix", TOPIC_SUBSCRIBE_VCS_BRANCH, baseParams())
        workspaceSub = subscribe(
            "workspace:$scopeSuffix", TOPIC_SUBSCRIBE_WORKSPACE, baseParams().put("directories", JSONArray().put("")),
        )
        if (includeStatus) {
            statusSub = subscribe(
                "vcs-status:$scopeSuffix", TOPIC_SUBSCRIBE_VCS_STATUS,
                baseParams().put("includePr", true).put("includeBranchChanges", true),
            )
        }
        if (activeSubs.isNotEmpty()) {
            activeRpc = liveRpc
            activeKey = nextKey
        }
    }

    fun stop() {
        activeRpc?.let { rpc -> activeSubs.forEach { sub -> runCatching { rpc.unsubscribeLiveViewTopic(sub.environmentId, sub.id) } } }
        activeSubs.clear()
        workspaceSub = null
        statusSub = null
        activeRpc = null
        activeKey = null
    }

    companion object {
        private val instances = AtomicLong()
        const val TOPIC_SUBSCRIBE_VCS_BRANCH = "subscribe_vcs_branch"
        const val TOPIC_SUBSCRIBE_WORKSPACE = "subscribe_workspace"
        const val TOPIC_SUBSCRIBE_VCS_STATUS = "subscribe_vcs_status"
    }
}

@Composable
internal fun BindGitLiveSubscriptions(
    coreClient: GoatCoreClient,
    environmentId: String,
    cwd: String?,
    threadId: String?,
    active: Boolean = true,
    onActiveChanged: (Boolean) -> Unit = {},
    onWorkspaceSubIdChanged: (String?) -> Unit = {},
    /** Set by a screen that shows the full status: subscribes `subscribe_vcs_status` and reports its subscription. */
    onStatusSubIdChanged: ((String?) -> Unit)? = null,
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
    val controller = remember(coreClient) {
        GitLiveSubscriptionController { envId, scopeId ->
            LiveHostRuntimeRegistry.resolve(coreClient)?.rpcCoordinator?.subscriptionIdForScope(envId, scopeId)
        }
    }
    val latestOnActiveChanged by rememberUpdatedState(onActiveChanged)
    val latestOnWorkspaceSubIdChanged by rememberUpdatedState(onWorkspaceSubIdChanged)
    val latestOnStatusSubIdChanged by rememberUpdatedState(onStatusSubIdChanged)
    val liveRpc = coreClient as? LiveViewHostRpc

    LaunchedEffect(controller, coreClient, liveRpc, environmentId, cwd, threadId, effectiveActive) {
        if (effectiveActive && !cwd.isNullOrBlank()) {
            val (targetEnv, rawThreadId) = decodeGitSubscriptionThread(environmentId, threadId)
            val (transportEnv, machineRef) = resolveGitSubscriptionRoute(coreClient, targetEnv)
            controller.start(liveRpc, transportEnv, cwd, rawThreadId, machineRef, includeStatus = latestOnStatusSubIdChanged != null)
            latestOnWorkspaceSubIdChanged(controller.activeWorkspaceSubId)
            latestOnStatusSubIdChanged?.invoke(controller.activeStatusSubId)
        } else {
            controller.stop()
            latestOnWorkspaceSubIdChanged(null)
            latestOnStatusSubIdChanged?.invoke(null)
        }
        latestOnActiveChanged(effectiveActive)
        if (!controller.isRunning) return@LaunchedEffect
        // Frames after a reconnect carry the replayed ids; tell the screen before it looks for its own.
        merge(GitLiveSubscriptionStore.vcsStatusByScopedCwd, GitLiveSubscriptionStore.workspaceChangesBySubId).collect {
            latestOnWorkspaceSubIdChanged(controller.activeWorkspaceSubId)
            latestOnStatusSubIdChanged?.invoke(controller.activeStatusSubId)
        }
    }
    DisposableEffect(controller) {
        onDispose {
            controller.stop()
            latestOnWorkspaceSubIdChanged(null)
            latestOnStatusSubIdChanged?.invoke(null)
            latestOnActiveChanged(false)
        }
    }
}

/** The machine and wire thread id of a thread a screen names, unpacking host-scoped and `goat2-remote:node:thread` ids. */
internal fun decodeGitSubscriptionThread(environmentId: String, threadId: String?): Pair<String, String?> {
    val scoped = threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.parse(it, environmentId) }
        ?: return environmentId to null
    val target = scoped.environmentId.ifBlank { environmentId }
    val rest = scoped.threadId.takeIf { it.startsWith(REMOTE_THREAD_PREFIX) }?.removePrefix(REMOTE_THREAD_PREFIX)
        ?: return target to scoped.threadId
    val separator = rest.indexOf(':')
    if (separator !in 1 until rest.lastIndex) return target to scoped.threadId
    val rawNode = rest.substring(0, separator)
    val node = runCatching { URLDecoder.decode(rawNode, "UTF-8") }.getOrDefault(rawNode).trim()
    return if (node.isEmpty()) target to scoped.threadId else node to rest.substring(separator + 1)
}

private const val REMOTE_THREAD_PREFIX = "goat2-remote:"

internal fun resolveGitSubscriptionRoute(
    coreClient: GoatCoreClient,
    targetEnvId: String,
): Pair<String, JSONObject?> {
    val target = targetEnvId.trim()
    if (target.isEmpty()) return "" to null
    val catalogEnv = coreClient.newTaskCatalog.value.environments.firstOrNull { it.environmentId == target }
    val fleet = catalogEnv?.fleet
    if (fleet != null && fleet.transportEnvironmentId.isNotBlank() && fleet.transportEnvironmentId != target) {
        return fleet.transportEnvironmentId to JSONObject().put("nodeId", target).put("name", catalogEnv.label.ifBlank { target })
    }
    val remoteMachines = (coreClient as? GoatRemoteMachinesSource)?.remoteMachines?.value.orEmpty()
    val peerName = remoteMachines[target]
    if (!peerName.isNullOrBlank()) {
        val hub = (coreClient as? FleetHubClient)?.fleetHubId?.value
            ?.takeIf { it.isNotBlank() && it != target && it !in remoteMachines }
            ?: coreClient.workspace.value.hosts.firstOrNull { it.isActive && it.id != target && it.id !in remoteMachines }?.id
            ?: coreClient.workspace.value.hosts.firstOrNull { it.isOnline && it.id != target && it.id !in remoteMachines }?.id
        if (!hub.isNullOrBlank()) return hub to JSONObject().put("nodeId", target).put("name", peerName)
    }
    return target to null
}
