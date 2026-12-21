package si.goat.mobile.features.prs.data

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
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.navigation.LocalWorkspacePaneVisible

/** Canonical `PullRequestChangeType` wire values (`crates/goat2-contracts/src/forge_pr.rs`). */
enum class PullRequestChangeType(val wireValue: String) {
    CHANGE("change"),
    RENAME_PURE("rename-pure"),
    RENAME_CHANGED("rename-changed"),
    NEW("new"),
    DELETED("deleted");

    companion object {
        fun fromWire(raw: String): PullRequestChangeType? =
            entries.firstOrNull { it.wireValue.equals(raw.trim(), ignoreCase = true) }
    }
}

/** Input for `pull_request_diff_file_contents` (`client_frame/pull_request_diff_file_contents.json`). */
data class PullRequestDiffFileContentsInput(
    val ref: PullRequestRef,
    val changeType: PullRequestChangeType,
    val oldPath: String,
    val newPath: String,
    val commit: String? = null,
    val cwd: String? = null,
    val threadId: String? = null,
)

/** Result for `pull_request_diff_file_contents`. */
data class PullRequestDiffFileContentsResult(
    val oldContent: String?,
    val newContent: String?,
    val truncated: Boolean = false,
    val binary: Boolean = false,
)

/** Live push event for `subscribe_pull_request` (`host_frame/pull_request_changed.json`). */
data class PullRequestChangedEvent(
    val subId: String,
    val host: String,
    val repository: String,
    val number: Int,
    val state: String,
    val title: String,
    val headBranch: String,
    val baseBranch: String,
    val isDraft: Boolean,
    val checksState: String?,
    val headSha: String?,
)

/** Live push event for `subscribe_pull_request_refreshes` (`host_frame/pull_request_refreshes.json`). */
data class PullRequestRefreshesEvent(
    val subId: String,
    val epoch: Long,
)

/** Decodes canonical PR live subscription push frames from the host. */
object PullRequestLiveSubscriptionDecoder {

    fun decodePullRequestChanged(frame: JSONObject): PullRequestChangedEvent? {
        if (frame.optString("type") != "pull_request_changed") return null
        val detail = frame.optJSONObject("detail") ?: return null
        val summary = detail.optJSONObject("summary") ?: return null
        val number = summary.optInt("number", 0)
        val repo = summary.optString("repository").trim()
        if (number <= 0 || repo.isEmpty()) return null
        return PullRequestChangedEvent(
            subId = frame.optString("subId"),
            host = summary.optString("host").ifBlank { "github.com" },
            repository = repo,
            number = number,
            state = summary.optString("state").ifBlank { "open" },
            title = summary.optString("title"),
            headBranch = summary.optString("headBranch"),
            baseBranch = summary.optString("baseBranch"),
            isDraft = summary.optBoolean("isDraft", false),
            checksState = if (summary.isNull("checksState")) null else summary.optString("checksState").ifBlank { null },
            headSha = if (detail.isNull("headSha")) null else detail.optString("headSha").ifBlank { null },
        )
    }

    fun decodePullRequestRefreshes(frame: JSONObject): PullRequestRefreshesEvent? {
        if (frame.optString("type") != "pull_request_refreshes") return null
        if (!frame.has("epoch") || frame.isNull("epoch")) return null
        return PullRequestRefreshesEvent(
            subId = frame.optString("subId"),
            epoch = frame.optLong("epoch", 0L),
        )
    }
}

/** Reactive store holding the latest PR refresh epochs and PR change pushes. */
object PullRequestLiveSubscriptionStore {
    private val _refreshEpochByEnv = MutableStateFlow<Map<String, Long>>(emptyMap())
    val refreshEpochByEnv: StateFlow<Map<String, Long>> = _refreshEpochByEnv.asStateFlow()

    private val _changesByKey = MutableStateFlow<Map<String, PullRequestChangedEvent>>(emptyMap())
    val changesByKey: StateFlow<Map<String, PullRequestChangedEvent>> = _changesByKey.asStateFlow()

    fun keyFor(host: String?, repository: String, number: Int): String =
        "${host?.trim().orEmpty().ifBlank { "github.com" }}:${repository.trim()}#$number"

    fun acceptFrame(environmentId: String, frame: JSONObject): Boolean {
        PullRequestLiveSubscriptionDecoder.decodePullRequestRefreshes(frame)?.let { ev ->
            _refreshEpochByEnv.update { it + (environmentId to ev.epoch) }
            return true
        }
        PullRequestLiveSubscriptionDecoder.decodePullRequestChanged(frame)?.let { ev ->
            val key = keyFor(ev.host, ev.repository, ev.number)
            _changesByKey.update { it + (key to ev) }
            return true
        }
        return false
    }

    internal fun resetForTesting() {
        _refreshEpochByEnv.value = emptyMap()
        _changesByKey.value = emptyMap()
    }
}

internal fun findMatchingLivePrChange(
    byKey: Map<String, PullRequestChangedEvent>,
    detailUrl: String?,
    target: PullRequestTarget,
): PullRequestChangedEvent? {
    val detailHost = detailUrl?.let { runCatching { java.net.URI(it).host }.getOrNull() }?.takeIf { it.isNotBlank() }
    val exactKey = PullRequestLiveSubscriptionStore.keyFor(detailHost, target.repository, target.number)
    byKey[exactKey]?.let { return it }
    if (detailHost != null) return null
    return byKey.values.firstOrNull { it.repository == target.repository && it.number == target.number }
}

internal fun recordChangedRefreshEpochs(
    epochs: Map<String, Long>,
    targetEnvs: Set<String>,
    seenRefreshEpochByEnv: MutableMap<String, Long>,
): Boolean {
    var bumped = false
    for ((envId, epoch) in epochs) {
        if (targetEnvs.isEmpty() || envId in targetEnvs) {
            if (seenRefreshEpochByEnv.put(envId, epoch) != epoch) bumped = true
        }
    }
    return bumped
}

internal fun applyLivePrChangeToDetail(
    existing: PullRequestDetail,
    ev: PullRequestChangedEvent,
): PullRequestDetail {
    val parsedState = when (ev.state.trim().lowercase()) {
        "open" -> PullRequestState.OPEN
        "closed" -> PullRequestState.CLOSED
        "merged" -> PullRequestState.MERGED
        else -> existing.state
    }
    return existing.copy(
        title = ev.title.ifBlank { existing.title },
        state = parsedState,
        isDraft = ev.isDraft,
        headBranch = ev.headBranch.ifBlank { existing.headBranch },
        baseBranch = ev.baseBranch.ifBlank { existing.baseBranch },
        headSha = ev.headSha ?: existing.headSha,
    )
}

/**
 * Lifecycle-bound host subscription controller for `subscribe_pull_request_refreshes` (PR list)
 * and `subscribe_pull_request` (PR detail). Unsubscribes immediately on [stop] so hidden screens never spin CPU.
 */
internal class PullRequestLiveSubscriptionController {
    private var activeRpc: LiveViewHostRpc? = null
    private val refreshSubByEnv = LinkedHashMap<String, String>()
    private var activeDetailKey: String? = null
    private var activeDetailSub: Pair<String, String>? = null

    val isRunning: Boolean get() = refreshSubByEnv.isNotEmpty() || activeDetailSub != null
    val activeSubIds: Set<String>
        get() = buildSet {
            addAll(refreshSubByEnv.values)
            activeDetailSub?.second?.let(::add)
        }

    fun startRefreshes(liveRpc: LiveViewHostRpc?, environmentIds: Collection<String>) {
        val normalized = environmentIds.mapNotNull { it.trim().takeIf { id -> id.isNotEmpty() } }.toSet()
        if (liveRpc == null || normalized.isEmpty()) {
            stopRefreshes()
            return
        }
        if (activeRpc != null && activeRpc !== liveRpc) stop()
        activeRpc = liveRpc
        val removed = refreshSubByEnv.keys - normalized
        for (envId in removed) {
            refreshSubByEnv.remove(envId)?.let { subId ->
                runCatching { liveRpc.unsubscribeLiveViewTopic(envId, subId) }
            }
        }
        for (envId in normalized) {
            if (envId !in refreshSubByEnv) {
                liveRpc.subscribeLiveViewTopicWithId(
                    scopeId = "pr-refreshes:$envId",
                    environmentId = envId,
                    topic = TOPIC_SUBSCRIBE_PR_REFRESHES,
                    params = null,
                )?.let { subId -> refreshSubByEnv[envId] = subId }
            }
        }
    }

    fun startDetail(
        liveRpc: LiveViewHostRpc?,
        target: PullRequestTarget,
        cwd: String?,
        host: String? = null,
        transportEnvironmentId: String? = null,
        machineRef: JSONObject? = null,
    ) {
        val cleanEnv = (transportEnvironmentId ?: target.environmentId).trim()
        val cleanCwd = cwd?.trim().orEmpty()
        val cleanRepo = target.repository.trim()
        val cleanHost = host?.trim().orEmpty().ifBlank { "github.com" }
        if (liveRpc == null || cleanEnv.isEmpty() || cleanCwd.isEmpty() || cleanRepo.isEmpty() || target.number <= 0) {
            stopDetail()
            return
        }
        val logicalEnv = target.environmentId.trim()
        val key = "$cleanEnv::$logicalEnv::$cleanCwd::$cleanHost:$cleanRepo#${target.number}"
        if (activeRpc === liveRpc && activeDetailKey == key) return
        stopDetail()
        activeRpc = liveRpc
        val params = JSONObject()
            .put("cwd", cleanCwd)
            .put(
                "pullRequest",
                JSONObject()
                    .put("host", cleanHost)
                    .put("repository", cleanRepo)
                    .put("number", target.number),
            )
            .apply { machineRef?.let { put("machine", JSONObject(it.toString())) } }
        liveRpc.subscribeLiveViewTopicWithId(
            scopeId = "pr:$logicalEnv:$cleanRepo#${target.number}",
            environmentId = cleanEnv,
            topic = TOPIC_SUBSCRIBE_PR,
            params = params,
        )?.let { subId ->
            activeDetailSub = cleanEnv to subId
            activeDetailKey = key
        }
    }

    fun stopRefreshes() {
        val rpc = activeRpc
        if (rpc != null) {
            for ((envId, subId) in refreshSubByEnv) {
                runCatching { rpc.unsubscribeLiveViewTopic(envId, subId) }
            }
        }
        refreshSubByEnv.clear()
        if (activeDetailSub == null) activeRpc = null
    }

    fun stopDetail() {
        val rpc = activeRpc
        val sub = activeDetailSub
        if (rpc != null && sub != null) {
            runCatching { rpc.unsubscribeLiveViewTopic(sub.first, sub.second) }
        }
        activeDetailSub = null
        activeDetailKey = null
        if (refreshSubByEnv.isEmpty()) activeRpc = null
    }

    fun stop() {
        stopRefreshes()
        stopDetail()
        activeRpc = null
    }

    companion object {
        const val TOPIC_SUBSCRIBE_PR = "subscribe_pull_request"
        const val TOPIC_SUBSCRIBE_PR_REFRESHES = "subscribe_pull_request_refreshes"
    }
}

@Composable
internal fun BindPullRequestRefreshesSubscriptions(
    coreClient: GoatCoreClient,
    environmentIds: List<String>,
    active: Boolean = true,
    onActiveChanged: (Boolean) -> Unit = {},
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
    val controller = remember { PullRequestLiveSubscriptionController() }
    val latestOnActiveChanged by rememberUpdatedState(onActiveChanged)
    val liveRpc = coreClient as? LiveViewHostRpc

    LaunchedEffect(controller, liveRpc, environmentIds, effectiveActive) {
        latestOnActiveChanged(effectiveActive)
        if (effectiveActive && environmentIds.isNotEmpty()) {
            controller.startRefreshes(liveRpc, environmentIds)
        } else {
            controller.stopRefreshes()
        }
    }
    DisposableEffect(controller) {
        onDispose {
            controller.stop()
            latestOnActiveChanged(false)
        }
    }
}

@Composable
internal fun BindPullRequestDetailSubscription(
    coreClient: GoatCoreClient,
    target: PullRequestTarget,
    cwd: String?,
    host: String? = null,
    active: Boolean = true,
    onActiveChanged: (Boolean) -> Unit = {},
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
    val controller = remember { PullRequestLiveSubscriptionController() }
    val latestOnActiveChanged by rememberUpdatedState(onActiveChanged)
    val liveRpc = coreClient as? LiveViewHostRpc

    LaunchedEffect(controller, coreClient, liveRpc, target, cwd, host, effectiveActive) {
        latestOnActiveChanged(effectiveActive)
        if (effectiveActive && !cwd.isNullOrBlank()) {
            val (transportEnv, machineRef) = resolvePrSubscriptionRoute(coreClient, target.environmentId)
            controller.startDetail(liveRpc, target, cwd, host, transportEnv, machineRef)
        } else {
            controller.stopDetail()
        }
    }
    DisposableEffect(controller) {
        onDispose {
            controller.stop()
            latestOnActiveChanged(false)
        }
    }
}

internal fun resolvePrSubscriptionRoute(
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
