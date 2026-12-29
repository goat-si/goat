package si.goat.mobile.features.settings.memory

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.library.MemoryStatus
import java.util.Locale

/** RN MemoryV2Screen.tsx:249-253 (`Overview | History | Configure`). */
enum class SettingsMemoryV2Tab(val label: String) {
    OVERVIEW("Overview"),
    HISTORY("History"),
    CONFIGURE("Configure"),
}

/** RN MemoryV2Screen.tsx:242-248 & Rust `MemoryHistoryRunKind` (`memory.rs:547`). */
enum class SettingsMemoryV2HistoryFilter(val label: String, val wireKind: String?) {
    ALL("All", null),
    DREAMING("Dreaming", "dreaming"),
    EXTRACTION("Extraction", "extraction"),
    EDIT("Edits", "edit"),
    REMOVE("Removals", "remove"),
    REVERT("Reverts", "revert"),
}

/** RN MemoryV2Screen.tsx:25 & Rust `MemoryEpisodicRetention` (`memory.rs:456`, default `90d`). */
enum class SettingsMemoryV2Retention(val label: String, val wire: String) {
    NEVER("Never", "never"),
    DAYS_30("30 days", "30d"),
    DAYS_90("90 days", "90d"),
    ;

    companion object {
        fun fromWire(raw: String?): SettingsMemoryV2Retention = when (raw?.trim()?.lowercase(Locale.US)) {
            "never" -> NEVER
            "30d" -> DAYS_30
            else -> DAYS_90
        }
    }
}

data class SettingsMemoryV2HistoryFileDiff(
    val path: String,
    val factsAdded: Int = 0,
    val factsMovedToHistory: Int = 0,
    val factsRemoved: Int = 0,
    val unifiedDiff: String = "",
)

data class SettingsMemoryV2HistoryRun(
    val runId: String,
    val kind: String,
    val at: String,
    val deviceLabel: String,
    val summary: String,
    val revertible: Boolean = false,
    val revertedBy: String? = null,
    val files: List<SettingsMemoryV2HistoryFileDiff> = emptyList(),
)

data class SettingsMemoryV2SearchHit(
    val path: String,
    val line: Int? = null,
    val excerpt: String,
)

data class SettingsMemoryV2FileDraft(
    val environmentId: String,
    val path: String,
    val content: String,
    val originalContent: String = content,
    val baseRevision: String? = null,
    val history: List<SettingsMemoryHistoryEntry> = emptyList(),
    val saving: Boolean = false,
    val error: String? = null,
    /** Set while the person has to choose between this text and a version saved elsewhere. */
    val conflict: MemoryConflict? = null,
    /** True while the person is asked whether a much shorter file is meant. */
    val confirmsShrink: Boolean = false,
) {
    val dirty: Boolean get() = content != originalContent
    val canSave: Boolean get() = dirty && !saving && conflict == null
}

data class SettingsMemoryV2Config(
    val memoryEnabled: Boolean = true,
    val retention: SettingsMemoryV2Retention = SettingsMemoryV2Retention.DAYS_90,
    val dreamEnabled: Boolean = false,
    val dreamRequireL1Approval: Boolean = false,
    /** The saved `memoryDreamAuthorizedProviders` rules ([MemoryDreamConsent]); null until the host reports its settings. */
    val dreamAuthorizedProviders: List<String>? = null,
    val syncEnabled: Boolean = false,
    val fileCount: Int = 0,
    val conflictCount: Int = 0,
) {
    fun applyPatch(patch: SettingsMemoryV2ConfigPatch): SettingsMemoryV2Config = copy(
        memoryEnabled = patch.memoryEnabled ?: memoryEnabled,
        retention = patch.retention ?: retention,
        dreamEnabled = patch.dreamEnabled ?: dreamEnabled,
        dreamRequireL1Approval = patch.dreamRequireL1Approval ?: dreamRequireL1Approval,
        dreamAuthorizedProviders = patch.memoryDreamAuthorizedProviders ?: dreamAuthorizedProviders,
    )
}

/**
 * Sparse patch matching flat top-level phone-allowed fields of `ClientFrame::UpdateSettings`
 * (`client_frame_host_settings.rs:254-292`, `phone_policy.rs:640-651`).
 */
data class SettingsMemoryV2ConfigPatch(
    val memoryEnabled: Boolean? = null,
    val retention: SettingsMemoryV2Retention? = null,
    val dreamEnabled: Boolean? = null,
    val dreamRequireL1Approval: Boolean? = null,
    /** The whole next list, which replaces the saved one. An empty list is a real value: every connected provider. */
    val memoryDreamAuthorizedProviders: List<String>? = null,
) {
    fun isEmpty(): Boolean =
        memoryEnabled == null && retention == null && dreamEnabled == null && dreamRequireL1Approval == null &&
            memoryDreamAuthorizedProviders == null

    fun toFlatUpdateSettingsJson(): JSONObject = JSONObject().apply {
        memoryEnabled?.let { put("memoryEnabled", it) }
        retention?.let { put("memoryEpisodicRetention", it.wire) }
        dreamEnabled?.let { put("memoryDreamEnabled", it) }
        dreamRequireL1Approval?.let { put("memoryDreamRequireL1Approval", it) }
        memoryDreamAuthorizedProviders?.let { put(MemoryDreamConsent.WIRE_KEY, JSONArray(it)) }
    }
}

object SettingsMemoryV2ControlIds {
    const val TAB_CHOICE = "memory.v2.tab"
    const val SEARCH_QUERY = "memory.v2.search"
    const val OVERVIEW_SUMMARY = "memory.v2.overviewSummary"
    const val HISTORY_FILTER = "memory.v2.historyFilter"
    const val CONFIG_ENABLED = "memory.v2.enabled"
    const val CONFIG_RETENTION = "memory.v2.retention"
    const val CONFIG_DREAM_ENABLED = "memory.v2.dreamEnabled"
    const val CONFIG_DREAM_L1_APPROVAL = "memory.v2.dreamL1Approval"
    const val SELECT_ENV_PREFIX = "memory.v2.selectEnv."
    const val EDIT_FILE_PREFIX = "memory.v2.editFile."
    const val REVERT_RUN_PREFIX = "memory.v2.revertRun."
}

internal object SettingsMemoryV2Parsers {
    fun parseConfigFromHostSettings(hostSettings: JSONObject?, status: MemoryStatus?): SettingsMemoryV2Config {
        val rawRetention = hostSettings?.optClean("memoryEpisodicRetention")?.ifEmpty { null }
        return SettingsMemoryV2Config(
            memoryEnabled = hostSettings?.optBoolean("memoryEnabled", true) ?: true,
            retention = SettingsMemoryV2Retention.fromWire(rawRetention),
            dreamEnabled = hostSettings?.optBoolean("memoryDreamEnabled", false) ?: false,
            dreamRequireL1Approval = hostSettings?.optBoolean("memoryDreamRequireL1Approval", false) ?: false,
            dreamAuthorizedProviders = hostSettings?.let { MemoryDreamConsent.parse(it.optJSONArray(MemoryDreamConsent.WIRE_KEY)) },
            syncEnabled = status?.syncEnabled ?: hostSettings?.optBoolean("memorySyncEnabled", false) ?: false,
            fileCount = status?.fileCount ?: 0,
            conflictCount = status?.conflictCount ?: 0,
        )
    }

    fun parseReadFile(environmentId: String, path: String, rawJson: String): SettingsMemoryV2FileDraft {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val doc = root.optJSONObject("memoryFile")
            ?: root.optJSONObject("value")?.optJSONObject("memoryFile")
            ?: root
        val content = doc.optClean("content")
        val resolvedPath = doc.optClean("path").ifEmpty { path }
        val rev = doc.optClean("revision").ifEmpty { doc.optClean("baseRevision") }.ifEmpty { null }
        return SettingsMemoryV2FileDraft(
            environmentId = environmentId,
            path = resolvedPath,
            content = content,
            originalContent = content,
            baseRevision = rev,
            history = SettingsMemoryFactsParsers.history(rawJson),
        )
    }

    fun parseSearchHits(rawJson: String): List<SettingsMemoryV2SearchHit> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val container = root.optJSONObject("memorySearch")
            ?: root.optJSONObject("value")?.optJSONObject("memorySearch")
            ?: root
        val arr = container.optJSONArray("hits")
            ?: container.optJSONArray("results")
            ?: root.optJSONArray("hits")
            ?: return emptyList()
        return buildList<SettingsMemoryV2SearchHit>(arr.length()) {
            for (i in 0 until arr.length()) {
                val h = arr.optJSONObject(i) ?: continue
                val path = h.optClean("path")
                if (path.isEmpty()) continue
                val excerpt = h.optClean("excerpt").ifEmpty { h.optClean("snippet") }
                val line = if (h.has("line") && !h.isNull("line")) h.optInt("line", -1).takeIf { it > 0 } else null
                add(SettingsMemoryV2SearchHit(path = path, line = line, excerpt = excerpt))
            }
        }.distinct()
    }

    /**
     * Parses canonical GOAT 2 `CommandValue.memoryHistoryRuns` (`JSONArray` at root or under `value`,
     * `command_value_ops.rs:91`, `memory.rs:569-581`) with legacy `runs`/`historyRuns` fallback.
     */
    fun parseHistoryRuns(rawJson: String): List<SettingsMemoryV2HistoryRun> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val valueObj = root.optJSONObject("value")
        val arr = root.optJSONArray("memoryHistoryRuns")
            ?: valueObj?.optJSONArray("memoryHistoryRuns")
            ?: root.optJSONObject("memoryHistoryRuns")?.let { it.optJSONArray("runs") ?: it.optJSONArray("historyRuns") }
            ?: valueObj?.optJSONObject("memoryHistoryRuns")?.let { it.optJSONArray("runs") ?: it.optJSONArray("historyRuns") }
            ?: root.optJSONArray("runs")
            ?: root.optJSONArray("historyRuns")
            ?: return emptyList()
        return buildList<SettingsMemoryV2HistoryRun>(arr.length()) {
            for (i in 0 until arr.length()) {
                val r = arr.optJSONObject(i) ?: continue
                val runId = r.optClean("runId").ifEmpty { r.optClean("id") }
                if (runId.isEmpty()) continue
                val filesArr = r.optJSONArray("files") ?: JSONArray()
                val files = buildList(filesArr.length()) {
                    for (j in 0 until filesArr.length()) {
                        val f = filesArr.optJSONObject(j) ?: continue
                        val p = f.optClean("path")
                        if (p.isEmpty()) continue
                        add(
                            SettingsMemoryV2HistoryFileDiff(
                                path = p,
                                factsAdded = f.optInt("factsAdded", 0),
                                factsMovedToHistory = f.optInt("factsMovedToHistory", 0),
                                factsRemoved = f.optInt("factsRemoved", 0),
                                unifiedDiff = f.optClean("unifiedDiff"),
                            ),
                        )
                    }
                }
                val deviceLabel = r.optClean("deviceLabel")
                    .ifEmpty { r.optClean("deviceId") }
                    .ifEmpty { r.optClean("actor") }
                    .ifEmpty { r.optClean("device") }
                add(
                    SettingsMemoryV2HistoryRun(
                        runId = runId,
                        kind = r.optClean("kind").ifEmpty { "edit" },
                        at = r.optClean("at").ifEmpty { r.optClean("createdAt") },
                        deviceLabel = deviceLabel,
                        summary = r.optClean("summary").ifEmpty { "Memory updated" },
                        revertible = r.optBoolean("revertible", false),
                        revertedBy = r.optClean("revertedBy").ifEmpty { null },
                        files = files,
                    ),
                )
            }
        }.distinctBy { it.runId }
    }

    fun groupLabelForPath(path: String): String {
        val norm = path.trim().trimStart('/').lowercase(Locale.US)
        return when {
            norm.startsWith("core/") || norm == "user.md" || norm == "memory.md" -> "Core"
            norm.startsWith("people/") -> "People"
            norm.startsWith("projects/") -> "Projects"
            norm.startsWith("agent/") || norm.startsWith("playbooks/") -> "Playbooks"
            norm.startsWith("bots/") -> "Bots"
            norm.startsWith("episodic/") -> "Recent notes"
            norm.startsWith("conflicts/") -> "Conflicts"
            else -> "Other"
        }
    }

    private fun JSONObject.optClean(key: String): String =
        if (isNull(key)) "" else optString(key, "").trim()
}
