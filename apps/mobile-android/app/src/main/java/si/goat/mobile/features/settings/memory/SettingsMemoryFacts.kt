package si.goat.mobile.features.settings.memory

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus

/** One slot of the prompt a new session starts with (crates/goat2-contracts/src/memory.rs MemoryEffectivePromptSlot). */
data class SettingsMemoryPromptSlot(
    val slot: String,
    val path: String?,
    val charsUsed: Int,
    val charsBudget: Int,
    val truncatedChars: Int,
    val included: Boolean,
    val reason: String?,
)

/** A read-only folder the computer also searches (MemoryExternalSourceStatus). */
data class SettingsMemorySource(
    val id: String,
    val label: String,
    val state: String,
    val fileCount: Int,
    val lastIndexedAt: String?,
    val error: String?,
)

data class SettingsMemoryPeer(val id: String, val name: String, val connected: Boolean, val lastSyncedAt: String?)

/** Dreaming and sync, from `memory_status`. */
data class SettingsMemoryStatus(
    val dreamLeader: String?,
    val dreamLastRunAt: String?,
    val dreamPendingSessions: Int,
    val dreamStage: String?,
    val syncEnabled: Boolean,
    val pendingRemovals: Int,
    val peers: List<SettingsMemoryPeer>,
)

/** What a computer says about its memory besides the files. A null part could not be loaded. */
data class SettingsMemoryFacts(
    val promptSlots: List<SettingsMemoryPromptSlot>? = null,
    val sources: List<SettingsMemorySource>? = null,
    /** Names this computer's entry in [SettingsMemoryStatusStore], which changes while the page is open. */
    val statusSubId: String? = null,
)

/** Search hits plus the computer's own word on whether it searched everything. */
class SettingsMemoryV2SearchResults(
    private val hits: List<SettingsMemoryV2SearchHit>,
    val incomplete: Boolean,
) : List<SettingsMemoryV2SearchHit> by hits {
    override fun equals(other: Any?): Boolean =
        if (other is SettingsMemoryV2SearchResults) hits == other.hits && incomplete == other.incomplete else hits == other

    override fun hashCode(): Int = hits.hashCode()
    override fun toString(): String = "$hits (incomplete=$incomplete)"
}

data class SettingsMemoryHistoryEntry(val at: String, val actor: String, val content: String)

internal object SettingsMemoryFactsParsers {
    fun promptSlots(raw: String): List<SettingsMemoryPromptSlot>? {
        val slots = payload(raw, "memoryEffectivePrompt")?.optJSONArray("slots") ?: return null
        return slots.objects().mapNotNull { slot ->
            SettingsMemoryPromptSlot(
                slot = slot.text("slot") ?: return@mapNotNull null,
                path = slot.text("path"),
                charsUsed = slot.optInt("charsUsed"),
                charsBudget = slot.optInt("charsBudget"),
                truncatedChars = slot.optInt("truncatedChars"),
                included = slot.optBoolean("included"),
                reason = slot.text("reason"),
            )
        }
    }

    fun sources(raw: String): List<SettingsMemorySource>? {
        val sources = payload(raw, "memoryExternalSources")?.optJSONArray("sources") ?: return null
        return sources.objects().mapNotNull { source ->
            val id = source.text("id") ?: return@mapNotNull null
            SettingsMemorySource(
                id = id,
                label = source.text("label") ?: id,
                state = source.text("state").orEmpty(),
                fileCount = source.optInt("fileCount"),
                lastIndexedAt = source.text("lastIndexedAt"),
                error = source.text("error"),
            )
        }
    }

    fun status(status: JSONObject) = SettingsMemoryStatus(
        dreamLeader = status.text("dreamLeaderDevice"),
        dreamLastRunAt = status.text("dreamLastRunAt"),
        dreamPendingSessions = status.optInt("dreamPendingSessions"),
        dreamStage = status.text("dreamStage"),
        syncEnabled = status.optBoolean("syncEnabled"),
        pendingRemovals = status.optInt("tombstoneCount"),
        peers = status.optJSONObject("sync")?.optJSONArray("peers").objects().mapNotNull { peer ->
            val id = peer.text("deviceId") ?: return@mapNotNull null
            SettingsMemoryPeer(
                id = id,
                name = peer.text("name") ?: id,
                connected = peer.text("state") in setOf("idle", "syncing", "caught_up"),
                lastSyncedAt = peer.text("lastSyncedAt"),
            )
        },
    )

    fun history(raw: String): List<SettingsMemoryHistoryEntry> =
        payload(raw, "memoryFile")?.optJSONArray("history").objects().map { entry ->
            SettingsMemoryHistoryEntry(entry.text("at").orEmpty(), entry.text("actor").orEmpty(), entry.optString("content"))
        }

    fun searchIncomplete(raw: String): Boolean = payload(raw, "memorySearch")?.optBoolean("incomplete") == true

    private fun payload(raw: String, key: String): JSONObject? {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        return root.optJSONObject(key) ?: root.optJSONObject("value")?.let { it.optJSONObject(key) ?: it } ?: root
    }

    private fun JSONArray?.objects(): List<JSONObject> =
        if (this == null) emptyList() else (0 until length()).mapNotNull(::optJSONObject)

    private fun JSONObject.text(key: String): String? = if (isNull(key)) null else optString(key).trim().takeIf { it.isNotEmpty() }
}

/**
 * The latest `memory_status` of each computer. Library subscribes to other computers through the same connection, so
 * Settings finds its own computer by the subscription it opened ([SettingsMemoryCache.ensureSubscribed]). A reconnect
 * gives that subscription a new id, and the computer's own device id joins the old one to the new one.
 */
internal object SettingsMemoryStatusStore {
    internal data class Statuses(
        private val deviceBySubId: Map<String, String> = emptyMap(),
        private val statusByDevice: Map<String, SettingsMemoryStatus> = emptyMap(),
    ) {
        fun of(subId: String?): SettingsMemoryStatus? = subId?.let(deviceBySubId::get)?.let(statusByDevice::get)

        fun with(subId: String, deviceId: String, status: SettingsMemoryStatus) =
            Statuses(deviceBySubId + (subId to deviceId), statusByDevice + (deviceId to status))
    }

    private val _statuses = MutableStateFlow(Statuses())
    val statuses: StateFlow<Statuses> = _statuses.asStateFlow()
    private val listener: (String, JSONObject) -> Unit = { _, frame ->
        val subId = frame.optString("subId")
        if (frame.optString("type") == "memory_status" && subId.isNotEmpty()) {
            frame.optJSONObject("status")?.let { status ->
                val deviceId = status.optString("deviceId").ifEmpty { subId }
                _statuses.update { it.with(subId, deviceId, SettingsMemoryFactsParsers.status(status)) }
            }
        }
    }

    fun attach() {
        HostLiveFeatureFrameBus.register(listener)
    }
}

/** Memory facts and accepted settings changes that one settings service holds between loads. */
internal class SettingsMemoryCache {
    private val factsByEnv = ConcurrentHashMap<String, SettingsMemoryFacts>()
    private val subscriptionByEnv = ConcurrentHashMap<String, Pair<String, String>>()
    private val confirmedPatchByEnv = ConcurrentHashMap<String, SettingsMemoryV2ConfigPatch>()
    private val lastHostRawByEnv = ConcurrentHashMap<String, String>()

    fun putFacts(environmentId: String, facts: SettingsMemoryFacts) {
        factsByEnv[environmentId] = facts
    }

    fun facts(): Map<String, SettingsMemoryFacts> = HashMap(factsByEnv)

    /** Subscribes once per connection, because a computer forgets its subscribers when the connection ends. */
    fun ensureSubscribed(environmentId: String, socketId: String, subscribe: () -> String?): String? {
        val current = subscriptionByEnv[environmentId]
        if (current?.first == socketId) return current.second
        val subId = subscribe() ?: return null
        subscriptionByEnv[environmentId] = socketId to subId
        return subId
    }

    /** An accepted change counts until the computer sends settings that differ from the ones it had then. */
    fun confirmedPatchFor(environmentId: String, hostSettings: JSONObject?): SettingsMemoryV2ConfigPatch? {
        hostSettings?.toString()?.let { raw ->
            if (lastHostRawByEnv[environmentId]?.let { it != raw } == true) confirmedPatchByEnv.remove(environmentId)
            lastHostRawByEnv[environmentId] = raw
        }
        return confirmedPatchByEnv[environmentId]
    }

    fun recordConfirmedPatch(environmentId: String, hostSettings: JSONObject?, patch: SettingsMemoryV2ConfigPatch) {
        hostSettings?.toString()?.let { lastHostRawByEnv[environmentId] = it }
        confirmedPatchByEnv.compute(environmentId) { _, previous ->
            SettingsMemoryV2ConfigPatch(
                memoryEnabled = patch.memoryEnabled ?: previous?.memoryEnabled,
                retention = patch.retention ?: previous?.retention,
                dreamEnabled = patch.dreamEnabled ?: previous?.dreamEnabled,
                dreamRequireL1Approval = patch.dreamRequireL1Approval ?: previous?.dreamRequireL1Approval,
                memoryDreamAuthorizedProviders = patch.memoryDreamAuthorizedProviders ?: previous?.memoryDreamAuthorizedProviders,
            )
        }
    }
}
