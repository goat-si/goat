package si.goat.mobile.core.rpc

import android.content.SharedPreferences
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadProjectLabel
import java.util.TreeMap

internal data class LiveProjectRecord(
    val id: String,
    val title: String,
    val workspaceRoot: String,
    val pinned: Boolean = false,
    val archived: Boolean = false,
    val repositoryKey: String? = null,
    val card: si.goat.mobile.core.models.ProjectCard? = null,
)

/**
 * Pure card deduplication, wire cursor delta merging, UTF-8 bounded SharedPreferences wrapper,
 * and 100-machine Home-only / `push/1` sync policy helpers backing [LiveGoatCoreClientCardsStore].
 */
internal object LiveGoatCoreClientCardsPolicy {
    fun machineNamesJson(hosts: List<si.goat.mobile.core.auth.HostConnectionSummary>): String? = if (hosts.isEmpty()) null else
        JSONObject().apply { hosts.forEach { if (it.id.isNotBlank() && it.name.isNotBlank()) put(it.id, it.name) } }.toString()

    const val CAPABILITY_PUSH_V1: String = "push/1"
    const val DEFAULT_PUSH_COALESCE_MS: Int = 300
    const val MIN_PUSH_COALESCE_MS: Int = 100
    const val MAX_PUSH_COALESCE_MS: Int = 2_000
    const val MAX_CURSOR_REMOTES: Int = 256
    const val MAX_PERSISTED_BASELINE_CARDS: Int = 256
    const val MAX_PERSISTED_BASELINE_BYTES_PER_ENV: Int = 256 * 1024
    const val MAX_PERSISTED_BASELINE_BYTES_TOTAL: Int = 512 * 1024

    internal data class ParsedProjectsPayload(
        val namesById: LinkedHashMap<String, String>,
        val rootsById: LinkedHashMap<String, String>,
        val records: ArrayList<LiveProjectRecord>,
    )

    fun parseProjectsPayload(arr: JSONArray): ParsedProjectsPayload {
        val map = LinkedHashMap<String, String>(arr.length())
        val roots = LinkedHashMap<String, String>(arr.length())
        val records = ArrayList<LiveProjectRecord>(arr.length())
        for (i in 0 until arr.length()) {
            val proj = arr.optJSONObject(i) ?: continue
            val id = proj.optNonNullString("id").trim()
            if (id.isEmpty()) continue
            val workspaceRoot = proj.optNonNullString("workspaceRoot").trim()
            val rawTitle = proj.optNonNullString("title").trim().ifEmpty { proj.optNonNullString("name").trim() }
            val title = ThreadProjectLabel.folderLabel(workspaceRoot, rawTitle.ifEmpty { null })
                ?: rawTitle.ifEmpty { LiveGoatCoreClientProjections.lastPathSegment(workspaceRoot).orEmpty() }
            val repositoryKey = ThreadProjectLabel.repositoryGroupingKey(proj)
            if (title.isNotEmpty()) map[id] = title
            if (workspaceRoot.isNotEmpty()) roots[id] = workspaceRoot
            records.add(
                LiveProjectRecord(
                    id = id,
                    title = title.ifEmpty { id },
                    workspaceRoot = workspaceRoot,
                    pinned = proj.optBoolean("pinned", proj.optNonNullString("pinnedAt").isNotBlank()),
                    archived = proj.optBoolean("archived", proj.optNonNullString("archivedAt").isNotBlank()),
                    repositoryKey = repositoryKey,
                    card = projectCard(proj),
                ),
            )
        }
        return ParsedProjectsPayload(namesById = map, rootsById = roots, records = records)
    }

    private fun projectCard(project: JSONObject) = si.goat.mobile.core.models.ProjectCard(
        title = project.optNonNullString("title"),
        hasCustomTitle = project.optBoolean("hasCustomTitle"),
        repository = project.optJSONObject("repositoryIdentity")?.let { of ->
            val origin = of.optJSONObject("origin")
            si.goat.mobile.core.ffi.RustSectionRepository(
                of.optNonNullString("canonicalKey"), of.optNullableString("displayName"), of.optNullableString("name"), of.optNullableString("rootPath"),
                origin?.optNullableString("canonicalKey"), origin?.optNullableString("displayName"),
            )
        },
        createdMs = LiveGoatCoreClientProjections.parseRfc3339Ms(project.optNonNullString("createdAt")),
        updatedMs = LiveGoatCoreClientProjections.parseRfc3339Ms(project.optNonNullString("updatedAt")),
    )

    fun projectNewTaskProjects(projectsByEnv: Map<String, List<LiveProjectRecord>>): List<NewTaskProject> =
        projectsByEnv.flatMap { (envId, list) ->
            list.map { proj ->
                NewTaskProject(
                    id = proj.id,
                    environmentId = envId,
                    title = proj.title,
                    workspaceRoot = proj.workspaceRoot,
                    scopeKey = proj.repositoryKey ?: "$envId:${proj.id}",
                    repositoryKey = proj.repositoryKey,
                    isArchived = proj.archived,
                )
            }
        }

    fun filterCardPages(
        cardPagesByEnv: Map<String, List<ProjectCardPageRecord>>,
        projectNamesByEnv: Map<String, Map<String, String>>,
        environmentId: String?,
        projectKey: String?,
    ): List<ProjectCardPageRecord> = cardPagesByEnv.values.flatten().filter { page ->
        val envMatch = environmentId == null || page.environmentId == environmentId || page.nodeId == environmentId
        val projTitle = page.projectId?.let { projectNamesByEnv[page.environmentId]?.get(it) }
        val projMatch = projectKey == null || page.projectId == projectKey ||
            (projTitle != null && projTitle.equals(projectKey, ignoreCase = true))
        envMatch && projMatch
    }

    fun applyThreadEventToCard(
        existing: ThreadSummary,
        runningOverride: Boolean?,
        excerptOverride: String?,
        eventTsMs: Long,
        nowMs: Long,
    ): ThreadSummary {
        val nextRunning = runningOverride ?: existing.isRunning
        val nextStatus = when {
            runningOverride == true -> ThreadListStatus.WORKING
            runningOverride == false && (existing.threadStatus == ThreadListStatus.WORKING || existing.threadStatus == ThreadListStatus.WAITING) ->
                if (existing.needsAttention) ThreadListStatus.APPROVAL else ThreadListStatus.READY
            else -> existing.threadStatus
        }
        val nextExcerpt = excerptOverride?.takeIf { it.isNotBlank() } ?: existing.lastMessagePreview
        val nextUpdated = maxOf(existing.updatedEpochMs, eventTsMs)
        return existing.copy(
            isRunning = nextRunning,
            threadStatus = nextStatus,
            lastMessagePreview = nextExcerpt,
            updatedEpochMs = nextUpdated,
            updatedRelativeLabel = LiveGoatCoreClientProjections.formatRelativeTime(nextUpdated, nowMs),
            activeRunStartedAtMs = if (nextRunning) existing.activeRunStartedAtMs ?: eventTsMs else null,
            workingDurationLabel = if (nextRunning) existing.workingDurationLabel else null,
            face = if (runningOverride == true) existing.face?.started() else existing.face,
        )
    }

    /** Zero-allocation exact UTF-8 byte length for enforcing byte caps accurately on CJK/emoji text. */
    fun utf8ByteLength(text: String): Int {
        var bytes = 0
        var i = 0
        val len = text.length
        while (i < len) {
            val c = text[i].code
            when {
                c < 0x80 -> bytes += 1
                c < 0x800 -> bytes += 2
                c in 0xD800..0xDBFF && i + 1 < len && text[i + 1].code in 0xDC00..0xDFFF -> {
                    bytes += 4
                    i += 1
                }
                else -> bytes += 3
            }
            i += 1
        }
        return bytes
    }

    fun serializePersistedBaseline(cursorObj: JSONObject, cards: List<String>): String {
        val cursorStr = cursorObj.toString()
        val sb = StringBuilder(cursorStr.length + 64 + cards.sumOf { it.length + 1 })
        sb.append("{\"cursor\":").append(cursorStr).append(",\"cards\":[")
        for (idx in cards.indices) {
            if (idx > 0) sb.append(',')
            sb.append(cards[idx])
        }
        sb.append("]}")
        return sb.toString()
    }

    fun settleThreadDetailSnapshot(
        current: si.goat.mobile.features.threads.ThreadDetailSnapshot?,
        nowMs: Long,
    ): si.goat.mobile.features.threads.ThreadDetailSnapshot? {
        return current?.let { ThreadRunState.ended(it) { nowMs } }
    }

    fun dedupCardsAndMetadata(
        cardsByEnv: Map<String, Map<String, ThreadSummary>>,
        metadataByEnv: Map<String, Map<String, ThreadListItemMetadata>>,
        includeMetadata: Boolean,
    ): Pair<ArrayList<ThreadSummary>, LinkedHashMap<String, ThreadListItemMetadata>?> {
        val totalCards = cardsByEnv.values.sumOf { it.size }
        val dedupCards = LinkedHashMap<String, ThreadSummary>(totalCards)
        val directIds = HashSet<String>(totalCards)
        val meta = if (includeMetadata) LinkedHashMap<String, ThreadListItemMetadata>(totalCards) else null
        for ((transportEnv, envMap) in cardsByEnv) {
            val envMetaMap = if (includeMetadata) metadataByEnv[transportEnv] else null
            for ((scopedId, card) in envMap) {
                val isDirect = card.environmentId == transportEnv
                val existing = dedupCards[scopedId]
                val take = when {
                    existing == null -> true
                    isDirect -> scopedId !in directIds
                    scopedId in directIds -> false
                    else -> card.updatedEpochMs > existing.updatedEpochMs
                }
                if (take) {
                    dedupCards[scopedId] = card
                    if (isDirect) directIds.add(scopedId)
                    envMetaMap?.get(scopedId)?.let { meta?.put(scopedId, it) }
                }
            }
        }
        return ArrayList(dedupCards.values) to meta
    }

    /**
     * Merges a `cards_caught_up` `delta: true` cursor onto [existingJson], updating top-level
     * `epoch` and `cardSeq` (plus legacy `local`), strictly sorting `remotes` ascending by
     * `nodeId` (required by Rust `goat2-contracts` `remote_list::deserialize`), capping to
     * [MAX_CURSOR_REMOTES], and omitting `"remotes"` when empty.
     */
    fun mergeCardsCursorDelta(existingJson: String?, deltaCursor: JSONObject): String {
        val base = existingJson?.let { runCatching { JSONObject(it) }.getOrNull() }
            ?: JSONObject(deltaCursor.toString())
        if (existingJson != null) {
            if (deltaCursor.has("epoch") && !deltaCursor.isNull("epoch")) {
                deltaCursor.optNonNullString("epoch").takeIf { it.isNotEmpty() }?.let { base.put("epoch", it) }
            }
            if (deltaCursor.has("cardSeq") && !deltaCursor.isNull("cardSeq")) {
                deltaCursor.optLong("cardSeq", -1L).takeIf { it >= 0L }?.let { base.put("cardSeq", it) }
            }
            deltaCursor.optJSONObject("local")?.let { base.put("local", it) }
        }
        val merged = TreeMap<String, JSONObject>()
        val existingRemotes = base.optJSONArray("remotes")
        if (existingRemotes != null) {
            for (i in 0 until existingRemotes.length()) {
                val o = existingRemotes.optJSONObject(i) ?: continue
                o.optNonNullString("nodeId").trim().takeIf { it.isNotEmpty() }?.let { merged[it] = o }
            }
        }
        val deltaRemotes = deltaCursor.optJSONArray("remotes")
        if (deltaRemotes != null) {
            for (i in 0 until deltaRemotes.length()) {
                val o = deltaRemotes.optJSONObject(i) ?: continue
                o.optNonNullString("nodeId").trim().takeIf { it.isNotEmpty() }?.let { merged[it] = o }
            }
        }
        if (merged.isEmpty()) {
            base.remove("remotes")
        } else {
            val arr = JSONArray()
            var count = 0
            for (entry in merged.values) {
                if (count >= MAX_CURSOR_REMOTES) break
                arr.put(entry)
                count += 1
            }
            base.put("remotes", arr)
        }
        return base.toString()
    }

    /**
     * Home-only `includeRemote` gate: only the designated home/active environment (or the first
     * ordered paired host when active is unset) requests relayed remote cards, preventing N x N
     * cross-machine fanout across 21-100 paired machines.
     */
    fun shouldIncludeRemoteCards(
        environmentId: String,
        activeEnvironmentId: String?,
        pairedHostIds: Collection<String>,
    ): Boolean {
        val cleanEnv = environmentId.trim()
        if (cleanEnv.isEmpty()) return false
        val cleanActive = activeEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanActive != null) return cleanEnv == cleanActive
        val firstHost = pairedHostIds.firstOrNull { it.isNotBlank() }?.trim()
        return firstHost == null || cleanEnv == firstHost
    }

    /** Drop redundant full `subscribe_fleet` on non-home hosts covered by `subscribe_fleet_summary`. */
    fun shouldSubscribeFullFleet(
        environmentId: String,
        activeEnvironmentId: String?,
        pairedHostIds: Collection<String>,
    ): Boolean = shouldIncludeRemoteCards(environmentId, activeEnvironmentId, pairedHostIds)

    /**
     * Builds `{"type":"set_push","coalesceMs":...}` only when the host advertises `push/1`,
     * clamping non-zero values to Rust's accepted `[100, 2000]` ms wire window.
     */
    fun buildSetPushFrameIfSupported(
        hostCapabilities: Set<String>,
        coalesceMs: Int = DEFAULT_PUSH_COALESCE_MS,
    ): JSONObject? {
        if (CAPABILITY_PUSH_V1 !in hostCapabilities) return null
        val wireMs = if (coalesceMs <= 0) 0 else coalesceMs.coerceIn(MIN_PUSH_COALESCE_MS, MAX_PUSH_COALESCE_MS)
        return JSONObject().put("type", "set_push").put("coalesceMs", wireMs)
    }

    /**
     * Enforces exact UTF-8 byte caps directly on `SharedPreferences("goat2_cards_cursors_v1")`
     * across cold restarts and offline hosts so the XML file never grows past 512 KiB total.
     */
    fun createBoundedBaselineStore(
        prefs: SharedPreferences,
        maxPerEnvBytes: Int = MAX_PERSISTED_BASELINE_BYTES_PER_ENV,
        maxTotalBytes: Int = MAX_PERSISTED_BASELINE_BYTES_TOTAL,
    ): FleetKeyValueStore = object : FleetKeyValueStore {
        private val writeLock = Any()

        override fun get(key: String): String? = prefs.getString(key, null)

        override fun put(key: String, value: String) {
            synchronized(writeLock) {
                if (value.isEmpty()) {
                    prefs.edit().remove(key).apply()
                    return
                }
                val newBytes = utf8ByteLength(value)
                if (newBytes > maxPerEnvBytes) {
                    prefs.edit().remove(key).apply()
                    return
                }
                var otherBytes = 0
                for ((existingKey, existingVal) in prefs.all) {
                    if (existingKey == key) continue
                    val str = existingVal as? String ?: continue
                    otherBytes += utf8ByteLength(str)
                }
                if (otherBytes + newBytes > maxTotalBytes) {
                    prefs.edit().remove(key).apply()
                    return
                }
                prefs.edit().putString(key, value).apply()
            }
        }
    }
}
