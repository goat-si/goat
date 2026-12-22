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
import si.goat.mobile.navigation.LocalWorkspacePaneVisible

// ---- PAR-11: Fleet Usage, Project Clones, Storage Cleanup & Settings live push models ----

data class FleetUsageMachineSnapshot(
    val nodeId: String,
    val name: String,
    val state: String,
    val lastSeenAt: String? = null,
    val providerCount: Int = 0,
)

data class FleetUsageSnapshotEvent(val subId: String, val seq: Long, val machines: List<FleetUsageMachineSnapshot>)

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

data class ProjectClonesSnapshotEvent(val subId: String, val clones: List<ProjectCloneRecord>)

data class StorageCleanupReportEvent(val subId: String, val reportJson: JSONObject?)

data class StorageCleanupRunEvent(val subId: String, val runJson: JSONObject)

// ---- PAR-08 & PAR-12: Secondary Settings / Proactive / Forge / Computer Use / Skills / Bot Notes models ----

data class WebhookDeliveryRecord(
    val deliveryId: String,
    val status: String,
    val receivedAt: String? = null,
    val error: String? = null,
    val payloadPreview: String? = null,
)

data class AppEventCatalogEntry(val id: String, val label: String, val description: String? = null)

data class AppEventAttemptRecord(
    val attemptId: String,
    val matched: Boolean,
    val status: String? = null,
    val createdAt: String? = null,
)

data class ComputerUseAppRecord(val app: String, val bundleId: String? = null)

data class ComputerUseAppsResult(val threadId: String, val apps: List<ComputerUseAppRecord>)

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

data class GlobalSkillsInventoryResult(val skills: List<GlobalSkillEntry>)

data class BotNotesWriteResult(val revision: String?, val noteCount: Int, val truncated: Boolean)

data class AppearanceSettingsResult(val theme: String?, val colorScheme: String?, val raw: JSONObject)

data class ForgeProviderStatusRecord(
    val provider: String,
    val configured: Boolean,
    val account: String? = null,
    val host: String? = null,
)

data class PublishRepositoryResult(val url: String?, val remoteName: String?, val raw: JSONObject)

data class DirectoryBrowseEntry(val name: String, val path: String, val isGitRepo: Boolean)

data class DirectoryBrowseResult(val cwd: String, val entries: List<DirectoryBrowseEntry>)

data class VcsPatchResult(val patch: String, val truncated: Boolean)

/** Decodes canonical `fleet_usage`, `fleet_usage_delta`, `project_clones`, and storage cleanup host push frames. */
object SettingsLiveSubscriptionDecoder {

    fun decodeFleetUsage(frame: JSONObject): FleetUsageSnapshotEvent? =
        if (frame.optString("type") != "fleet_usage") null else FleetUsageSnapshotEvent(
            subId = frame.optString("subId"),
            seq = frame.optLong("seq", 0L),
            machines = parseMachines(frame.optJSONArray("machines")),
        )

    fun decodeFleetUsageDelta(frame: JSONObject): FleetUsageDeltaEvent? {
        if (frame.optString("type") != "fleet_usage_delta") return null
        val removedArr = frame.optJSONArray("removed") ?: JSONArray()
        val removed = buildList(removedArr.length()) {
            for (i in 0 until removedArr.length()) removedArr.optString(i).trim().takeIf(String::isNotEmpty)?.let(::add)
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
                val cloneId = obj.optString("cloneId").trim().ifEmpty { continue }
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
        return ProjectClonesSnapshotEvent(frame.optString("subId"), clones)
    }

    fun decodeStorageCleanupReport(frame: JSONObject): StorageCleanupReportEvent? =
        if (frame.optString("type") != "storage_cleanup_report") null
        else StorageCleanupReportEvent(frame.optString("subId"), frame.optJSONObject("report"))

    fun decodeStorageCleanupRun(frame: JSONObject): StorageCleanupRunEvent? {
        if (frame.optString("type") != "storage_cleanup_run") return null
        val run = frame.optJSONObject("run") ?: return null
        return StorageCleanupRunEvent(frame.optString("subId"), run)
    }

    private fun parseMachines(arr: JSONArray?): List<FleetUsageMachineSnapshot> =
        if (arr == null) emptyList() else buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val entry = arr.optJSONObject(i) ?: continue
                val machine = entry.optJSONObject("machine") ?: continue
                val nodeId = machine.optString("nodeId").trim().ifEmpty { continue }
                add(
                    FleetUsageMachineSnapshot(
                        nodeId = nodeId,
                        name = machine.optString("name").ifBlank { nodeId },
                        state = entry.optString("state").ifBlank { "offline" },
                        lastSeenAt = entry.optNonNull("lastSeenAt"),
                        providerCount = entry.optJSONArray("providers")?.length() ?: 0,
                    ),
                )
            }
        }

    private fun JSONObject.optNonNull(key: String): String? =
        if (!has(key) || isNull(key)) null else optString(key).trim().ifEmpty { null }
}

/** Reactive store tracking live fleet usage, project clones, storage cleanup, phones, and client settings per environment. */
object SettingsLiveSubscriptionStore {
    private val _fleetUsageByEnv = MutableStateFlow<Map<String, Map<String, FleetUsageMachineSnapshot>>>(emptyMap())
    val fleetUsageByEnv: StateFlow<Map<String, Map<String, FleetUsageMachineSnapshot>>> = _fleetUsageByEnv.asStateFlow()

    private val _clonesByEnv = MutableStateFlow<Map<String, List<ProjectCloneRecord>>>(emptyMap())
    val clonesByEnv: StateFlow<Map<String, List<ProjectCloneRecord>>> = _clonesByEnv.asStateFlow()

    private val _storageCleanupReportByEnv = MutableStateFlow<Map<String, StorageCleanupReportEvent>>(emptyMap())
    val storageCleanupReportByEnv: StateFlow<Map<String, StorageCleanupReportEvent>> = _storageCleanupReportByEnv.asStateFlow()

    private val _storageCleanupRunByEnv = MutableStateFlow<Map<String, StorageCleanupRunEvent>>(emptyMap())
    val storageCleanupRunByEnv: StateFlow<Map<String, StorageCleanupRunEvent>> = _storageCleanupRunByEnv.asStateFlow()

    private val _appearanceByEnv = MutableStateFlow<Map<String, JSONObject>>(emptyMap())
    val appearanceByEnv: StateFlow<Map<String, JSONObject>> = _appearanceByEnv.asStateFlow()

    private val _keybindingsByEnv = MutableStateFlow<Map<String, JSONArray>>(emptyMap())
    val keybindingsByEnv: StateFlow<Map<String, JSONArray>> = _keybindingsByEnv.asStateFlow()

    private val _signInChangedByEnv = MutableStateFlow<Map<String, String>>(emptyMap())
    val signInChangedByEnv: StateFlow<Map<String, String>> = _signInChangedByEnv.asStateFlow()

    private val _phonesByEnv = MutableStateFlow<Map<String, JSONArray>>(emptyMap())
    val phonesByEnv: StateFlow<Map<String, JSONArray>> = _phonesByEnv.asStateFlow()

    private val _phonePairingByEnv = MutableStateFlow<Map<String, JSONObject>>(emptyMap())
    val phonePairingByEnv: StateFlow<Map<String, JSONObject>> = _phonePairingByEnv.asStateFlow()

    fun acceptFrame(environmentId: String, frame: JSONObject): Boolean {
        SettingsLiveSubscriptionDecoder.decodeFleetUsage(frame)?.let { snap ->
            _fleetUsageByEnv.update { it + (environmentId to snap.machines.associateBy { m -> m.nodeId }) }
            return true
        }
        SettingsLiveSubscriptionDecoder.decodeFleetUsageDelta(frame)?.let { delta ->
            _fleetUsageByEnv.update { current ->
                val existing = (current[environmentId] ?: emptyMap()).toMutableMap()
                delta.removedNodeIds.forEach(existing::remove)
                delta.updated.forEach { existing[it.nodeId] = it }
                current + (environmentId to existing)
            }
            return true
        }
        SettingsLiveSubscriptionDecoder.decodeProjectClones(frame)?.let { snap ->
            _clonesByEnv.update { it + (environmentId to snap.clones) }
            return true
        }
        SettingsLiveSubscriptionDecoder.decodeStorageCleanupReport(frame)?.let { report ->
            _storageCleanupReportByEnv.update { it + (environmentId to report) }
            return true
        }
        SettingsLiveSubscriptionDecoder.decodeStorageCleanupRun(frame)?.let { run ->
            _storageCleanupRunByEnv.update { it + (environmentId to run) }
            return true
        }
        return when (frame.optString("type")) {
            "appearance_updated" -> {
                frame.optJSONObject("appearance")?.let { app -> _appearanceByEnv.update { it + (environmentId to app) } }
                true
            }
            "keybindings_updated" -> {
                _keybindingsByEnv.update { it + (environmentId to (frame.optJSONArray("rules") ?: JSONArray())) }
                true
            }
            "sign_in_changed" -> {
                frame.optString("kind").trim().takeIf(String::isNotEmpty)?.let { kind ->
                    _signInChangedByEnv.update { it + (environmentId to kind) }
                }
                true
            }
            "phones" -> {
                _phonesByEnv.update { it + (environmentId to (frame.optJSONArray("phones") ?: JSONArray())) }
                true
            }
            "phone_pairing", "phone_pairing_ended", "phone_invite_ended" -> {
                _phonePairingByEnv.update { it + (environmentId to frame) }
                true
            }
            else -> false
        }
    }

    fun clearEnvironment(environmentId: String) {
        _fleetUsageByEnv.update { it - environmentId }
        _clonesByEnv.update { it - environmentId }
        _storageCleanupReportByEnv.update { it - environmentId }
        _storageCleanupRunByEnv.update { it - environmentId }
        _appearanceByEnv.update { it - environmentId }
        _keybindingsByEnv.update { it - environmentId }
        _signInChangedByEnv.update { it - environmentId }
        _phonesByEnv.update { it - environmentId }
        _phonePairingByEnv.update { it - environmentId }
    }

    internal fun resetForTesting() {
        _fleetUsageByEnv.value = emptyMap()
        _clonesByEnv.value = emptyMap()
        _storageCleanupReportByEnv.value = emptyMap()
        _storageCleanupRunByEnv.value = emptyMap()
        _appearanceByEnv.value = emptyMap()
        _keybindingsByEnv.value = emptyMap()
        _signInChangedByEnv.value = emptyMap()
        _phonesByEnv.value = emptyMap()
        _phonePairingByEnv.value = emptyMap()
    }
}

/** Snapshot of live Settings subscription state collected by active Settings screens. */
data class SettingsLiveSubscriptionSnapshot(
    val fleetUsageByEnv: Map<String, Map<String, FleetUsageMachineSnapshot>> = emptyMap(),
    val clonesByEnv: Map<String, List<ProjectCloneRecord>> = emptyMap(),
) {
    val activeClones: List<ProjectCloneRecord>
        get() = clonesByEnv.values.flatten().filter { clone ->
            clone.phase.trim().lowercase() !in setOf("completed", "cancelled", "canceled")
        }

    val liveMachineCount: Int get() = fleetUsageByEnv.values.sumOf { it.size }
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
        val normalized = environmentIds.mapNotNull { it.trim().takeIf(String::isNotEmpty) }.toSet()
        if (liveRpc == null || normalized.isEmpty()) {
            stop()
            return
        }
        if (activeRpc != null && activeRpc !== liveRpc) stop()
        activeRpc = liveRpc
        for (envId in subsByEnv.keys - normalized) {
            subsByEnv.remove(envId)?.let { (fleetSub, cloneSub) ->
                fleetSub?.let { runCatching { liveRpc.unsubscribeLiveViewTopic(envId, it) } }
                cloneSub?.let { runCatching { liveRpc.unsubscribeLiveViewTopic(envId, it) } }
            }
        }
        for (envId in normalized) {
            if (envId !in subsByEnv) {
                val fleetSub = liveRpc.subscribeLiveViewTopicWithId("fleet-usage:$envId", envId, TOPIC_SUBSCRIBE_FLEET_USAGE, null)
                val cloneSub = liveRpc.subscribeLiveViewTopicWithId("project-clones:$envId", envId, TOPIC_SUBSCRIBE_PROJECT_CLONES, null)
                if (fleetSub != null || cloneSub != null) subsByEnv[envId] = fleetSub to cloneSub
            }
        }
    }

    fun stop() {
        activeRpc?.let { rpc ->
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
        if (effectiveActive && environmentIds.isNotEmpty()) controller.start(liveRpc, environmentIds) else controller.stop()
    }
    DisposableEffect(controller) { onDispose { controller.stop() } }
}

/** Lifecycle-aware observer of [SettingsLiveSubscriptionStore] that pauses automatically when stopped. */
@Composable
fun rememberSettingsLiveSubscriptionSnapshot(): State<SettingsLiveSubscriptionSnapshot> {
    val fleetUsage by SettingsLiveSubscriptionStore.fleetUsageByEnv.collectAsStateWithLifecycle()
    val clones by SettingsLiveSubscriptionStore.clonesByEnv.collectAsStateWithLifecycle()
    return remember { derivedStateOf { SettingsLiveSubscriptionSnapshot(fleetUsage, clones) } }
}
