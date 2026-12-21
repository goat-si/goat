package si.goat.mobile.features.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.account.account
import si.goat.mobile.features.settings.scheduledtasks.delta
import si.goat.mobile.features.settings.account.machines
import si.goat.mobile.features.settings.pages.providers
import si.goat.mobile.navigation.LocalWorkspacePaneVisible

// ---- PAR-11: Fleet Usage & Project Clones live push models ----

data class FleetUsageMachineSnapshot(
    val nodeId: String,
    val name: String,
    val state: String,
    val lastSeenAt: String? = null,
    val providerCount: Int = 0,
)

data class FleetUsageSnapshotEvent(
    val subId: String,
    val seq: Long,
    val machines: List<FleetUsageMachineSnapshot>,
)

data class FleetUsageDeltaEvent(
    val subId: String,
    val seq: Long,
    val updated: List<FleetUsageMachineSnapshot>,
    val removedNodeIds: List<String>,
)

data class ProjectCloneRecord(
    val cloneId: String,
    val projectId: String?,
    val remoteUrl: String,
    val destinationPath: String,
    val phase: String,
    val stage: String?,
    val percent: Int?,
    val detail: String?,
    val stalled: Boolean,
    val error: String?,
    val sequence: Long,
)

data class ProjectClonesSnapshotEvent(
    val subId: String,
    val clones: List<ProjectCloneRecord>,
)

// ---- PAR-08 & PAR-12: Secondary Settings / Proactive / Forge / Computer Use / Skills / Bot Notes models ----

data class WebhookDeliveryRecord(
    val deliveryId: String,
    val status: String,
    val receivedAt: String? = null,
    val error: String? = null,
    val payloadPreview: String? = null,
)

data class AppEventCatalogEntry(
    val id: String,
    val label: String,
    val description: String? = null,
)

data class AppEventAttemptRecord(
    val attemptId: String,
    val matched: Boolean,
    val status: String? = null,
    val createdAt: String? = null,
)

data class ComputerUseAppRecord(
    val app: String,
    val bundleId: String? = null,
)

data class ComputerUseAppsResult(
    val threadId: String,
    val apps: List<ComputerUseAppRecord>,
)

data class ComputerUsePermissionsResult(
    val platform: String,
    val state: String,
    val accessibility: String?,
    val screenRecording: String?,
    val nextStep: String?,
    val checkedAt: Long?,
)

data class ComputerUseControlStateResult(
    val emergencyStopped: Boolean,
    val reason: String? = null,
    val stoppedAt: Long? = null,
)

data class GlobalSkillEntry(
    val name: String,
    val description: String? = null,
    val path: String? = null,
    val builtIn: Boolean = false,
)

data class GlobalSkillsInventoryResult(
    val skills: List<GlobalSkillEntry>,
)

data class BotNotesWriteResult(
    val revision: String?,
    val noteCount: Int,
    val truncated: Boolean,
)

data class AppearanceSettingsResult(
    val theme: String?,
    val colorScheme: String?,
    val raw: JSONObject,
)

data class ForgeProviderStatusRecord(
    val provider: String,
    val configured: Boolean,
    val account: String? = null,
    val host: String? = null,
)

data class PublishRepositoryResult(
    val url: String?,
    val remoteName: String?,
    val raw: JSONObject,
)

data class DirectoryBrowseEntry(
    val name: String,
    val path: String,
    val isGitRepo: Boolean,
)

data class DirectoryBrowseResult(
    val cwd: String,
    val entries: List<DirectoryBrowseEntry>,
)

data class VcsPatchResult(
    val patch: String,
    val truncated: Boolean,
)

/** Decodes canonical `fleet_usage`, `fleet_usage_delta`, and `project_clones` host push frames. */
object SettingsLiveSubscriptionDecoder {

    fun decodeFleetUsage(frame: JSONObject): FleetUsageSnapshotEvent? {
        if (frame.optString("type") != "fleet_usage") return null
        return FleetUsageSnapshotEvent(
            subId = frame.optString("subId"),
            seq = frame.optLong("seq", 0L),
            machines = parseMachines(frame.optJSONArray("machines")),
        )
    }

    fun decodeFleetUsageDelta(frame: JSONObject): FleetUsageDeltaEvent? {
        if (frame.optString("type") != "fleet_usage_delta") return null
        val removedArr = frame.optJSONArray("removed") ?: JSONArray()
        val removed = buildList(removedArr.length()) {
            for (i in 0 until removedArr.length()) {
                removedArr.optString(i).trim().takeIf { it.isNotEmpty() }?.let(::add)
            }
        }
        return FleetUsageDeltaEvent(
            subId = frame.optString("subId"),
            seq = frame.optLong("seq", 0L),
            updated = parseMachines(frame.optJSONArray("updated")),
            removedNodeIds = removed,
        )
    }

    fun decodeProjectClones(frame: JSONObject): ProjectClonesSnapshotEvent? {
        if (frame.optString("type") != "project_clones") return null
        val arr = frame.optJSONArray("clones") ?: JSONArray()
        val clones = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val cloneId = obj.optString("cloneId").trim()
                if (cloneId.isEmpty()) continue
                add(
                    ProjectCloneRecord(
                        cloneId = cloneId,
                        projectId = obj.optNonNull("projectId"),
                        remoteUrl = obj.optString("remoteUrl"),
                        destinationPath = obj.optString("destinationPath"),
                        phase = obj.optString("phase").ifBlank { "running" },
                        stage = obj.optNonNull("stage"),
                        percent = if (obj.has("percent") && !obj.isNull("percent")) obj.optInt("percent") else null,
                        detail = obj.optNonNull("detail"),
                        stalled = obj.optBoolean("stalled", false),
                        error = obj.optNonNull("error"),
                        sequence = obj.optLong("sequence", 0L),
                    ),
                )
            }
        }
        return ProjectClonesSnapshotEvent(
            subId = frame.optString("subId"),
            clones = clones,
        )
    }

    private fun parseMachines(arr: JSONArray?): List<FleetUsageMachineSnapshot> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val entry = arr.optJSONObject(i) ?: continue
                val machine = entry.optJSONObject("machine") ?: continue
                val nodeId = machine.optString("nodeId").trim()
                if (nodeId.isEmpty()) continue
                val providers = entry.optJSONArray("providers")
                add(
                    FleetUsageMachineSnapshot(
                        nodeId = nodeId,
                        name = machine.optString("name").ifBlank { nodeId },
                        state = entry.optString("state").ifBlank { "offline" },
                        lastSeenAt = entry.optNonNull("lastSeenAt"),
                        providerCount = providers?.length() ?: 0,
                    ),
                )
            }
        }
    }

    private fun JSONObject.optNonNull(key: String): String? =
        if (!has(key) || isNull(key)) null else optString(key).trim().ifEmpty { null }
}

/** Reactive store tracking live fleet usage and active project clones per environment. */
object SettingsLiveSubscriptionStore {
    private val _fleetUsageByEnv = MutableStateFlow<Map<String, Map<String, FleetUsageMachineSnapshot>>>(emptyMap())
    val fleetUsageByEnv: StateFlow<Map<String, Map<String, FleetUsageMachineSnapshot>>> = _fleetUsageByEnv.asStateFlow()

    private val _clonesByEnv = MutableStateFlow<Map<String, List<ProjectCloneRecord>>>(emptyMap())
    val clonesByEnv: StateFlow<Map<String, List<ProjectCloneRecord>>> = _clonesByEnv.asStateFlow()

    fun acceptFrame(environmentId: String, frame: JSONObject): Boolean {
        SettingsLiveSubscriptionDecoder.decodeFleetUsage(frame)?.let { snap ->
            _fleetUsageByEnv.update { it + (environmentId to snap.machines.associateBy { m -> m.nodeId }) }
            return true
        }
        SettingsLiveSubscriptionDecoder.decodeFleetUsageDelta(frame)?.let { delta ->
            _fleetUsageByEnv.update { current ->
                val existing = (current[environmentId] ?: emptyMap()).toMutableMap()
                for (removed in delta.removedNodeIds) existing.remove(removed)
                for (updated in delta.updated) existing[updated.nodeId] = updated
                current + (environmentId to existing)
            }
            return true
        }
        SettingsLiveSubscriptionDecoder.decodeProjectClones(frame)?.let { snap ->
            _clonesByEnv.update { it + (environmentId to snap.clones) }
            return true
        }
        return false
    }

    internal fun resetForTesting() {
        _fleetUsageByEnv.value = emptyMap()
        _clonesByEnv.value = emptyMap()
    }
}

/** Snapshot of live Settings subscription state collected by active Settings screens. */
data class SettingsLiveSubscriptionSnapshot(
    val fleetUsageByEnv: Map<String, Map<String, FleetUsageMachineSnapshot>> = emptyMap(),
    val clonesByEnv: Map<String, List<ProjectCloneRecord>> = emptyMap(),
) {
    val activeClones: List<ProjectCloneRecord>
        get() = clonesByEnv.values.flatten().filter { clone ->
            val phase = clone.phase.trim().lowercase()
            phase != "completed" && phase != "cancelled" && phase != "canceled"
        }

    val liveMachineCount: Int
        get() = fleetUsageByEnv.values.sumOf { it.size }
}

/**
 * Lifecycle-bound host subscription controller for `subscribe_fleet_usage` and
 * `subscribe_project_clones`. Unsubscribes cleanly on [stop] so hidden Settings screens never spin CPU.
 */
internal class SettingsLiveSubscriptionController {
    private var activeRpc: LiveViewHostRpc? = null
    private val subsByEnv = LinkedHashMap<String, Pair<String?, String?>>()

    val isRunning: Boolean get() = subsByEnv.isNotEmpty()
    val activeEnvironmentIds: Set<String> get() = subsByEnv.keys.toSet()
    val activeSubIds: Set<String>
        get() = buildSet {
            for ((fleetSub, cloneSub) in subsByEnv.values) {
                fleetSub?.let(::add)
                cloneSub?.let(::add)
            }
        }

    fun start(liveRpc: LiveViewHostRpc?, environmentIds: Collection<String>) {
        val normalized = environmentIds.mapNotNull { it.trim().takeIf { id -> id.isNotEmpty() } }.toSet()
        if (liveRpc == null || normalized.isEmpty()) {
            stop()
            return
        }
        if (activeRpc != null && activeRpc !== liveRpc) stop()
        activeRpc = liveRpc
        val removed = subsByEnv.keys - normalized
        for (envId in removed) {
            subsByEnv.remove(envId)?.let { (fleetSub, cloneSub) ->
                fleetSub?.let { runCatching { liveRpc.unsubscribeLiveViewTopic(envId, it) } }
                cloneSub?.let { runCatching { liveRpc.unsubscribeLiveViewTopic(envId, it) } }
            }
        }
        for (envId in normalized) {
            if (envId !in subsByEnv) {
                val fleetSub = liveRpc.subscribeLiveViewTopicWithId(
                    scopeId = "fleet-usage:$envId",
                    environmentId = envId,
                    topic = TOPIC_SUBSCRIBE_FLEET_USAGE,
                    params = null,
                )
                val cloneSub = liveRpc.subscribeLiveViewTopicWithId(
                    scopeId = "project-clones:$envId",
                    environmentId = envId,
                    topic = TOPIC_SUBSCRIBE_PROJECT_CLONES,
                    params = null,
                )
                if (fleetSub != null || cloneSub != null) {
                    subsByEnv[envId] = fleetSub to cloneSub
                }
            }
        }
    }

    fun stop() {
        val rpc = activeRpc
        if (rpc != null) {
            for ((envId, subs) in subsByEnv) {
                subs.first?.let { runCatching { rpc.unsubscribeLiveViewTopic(envId, it) } }
                subs.second?.let { runCatching { rpc.unsubscribeLiveViewTopic(envId, it) } }
            }
        }
        subsByEnv.clear()
        activeRpc = null
    }

    companion object {
        const val TOPIC_SUBSCRIBE_FLEET_USAGE = "subscribe_fleet_usage"
        const val TOPIC_SUBSCRIBE_PROJECT_CLONES = "subscribe_project_clones"
    }
}

/**
 * Starts/stops Settings live fleet-usage & project-clone subscriptions strictly while the Settings
 * screen is visible and [Lifecycle.State.STARTED].
 */
@Composable
internal fun BindSettingsLiveSubscriptions(
    environmentIds: List<String>,
    active: Boolean = true,
    liveRpc: LiveViewHostRpc? = LiveSettingsSuiteRuntimeBindings.liveViewHttp,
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
    val controller = remember { SettingsLiveSubscriptionController() }

    LaunchedEffect(controller, liveRpc, environmentIds, effectiveActive) {
        if (effectiveActive && environmentIds.isNotEmpty()) {
            controller.start(liveRpc, environmentIds)
        } else {
            controller.stop()
        }
    }
    DisposableEffect(controller) {
        onDispose { controller.stop() }
    }
}

/** Lifecycle-aware observer of [SettingsLiveSubscriptionStore] that pauses automatically when stopped. */
@Composable
fun rememberSettingsLiveSubscriptionSnapshot(): State<SettingsLiveSubscriptionSnapshot> {
    val fleetUsage by SettingsLiveSubscriptionStore.fleetUsageByEnv.collectAsStateWithLifecycle()
    val clones by SettingsLiveSubscriptionStore.clonesByEnv.collectAsStateWithLifecycle()
    return remember {
        derivedStateOf {
            SettingsLiveSubscriptionSnapshot(
                fleetUsageByEnv = fleetUsage,
                clonesByEnv = clones,
            )
        }
    }
}
