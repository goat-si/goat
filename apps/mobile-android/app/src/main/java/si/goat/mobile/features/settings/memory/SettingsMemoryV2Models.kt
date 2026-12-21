package si.goat.mobile.features.settings.memory

import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale

/** RN MemoryV2Screen.tsx:249-253 (`Overview | History | Configure`). */
enum class SettingsMemoryV2Tab(val label: String) {
    OVERVIEW("Overview"),
    HISTORY("History"),
    CONFIGURE("Configure"),
}

/** RN MemoryV2Screen.tsx:242-248 history filter pills. */
enum class SettingsMemoryV2HistoryFilter(val label: String, val wireKind: String?) {
    ALL("All", null),
    DREAMING("Dreaming", "dreaming"),
    EXTRACTION("Extraction", "extraction"),
    EDIT("Edits", "edit"),
    REVERT("Reverts", "revert"),
}

/** RN MemoryV2Screen.tsx:25 (`never | 30d | 90d`). */
enum class SettingsMemoryV2Retention(val label: String, val wire: String) {
    NEVER("Never", "never"),
    DAYS_30("30 days", "30d"),
    DAYS_90("90 days", "90d"),
    ;

    companion object {
        fun fromWire(raw: String?): SettingsMemoryV2Retention = when (raw?.trim()?.lowercase(Locale.US)) {
            "never" -> NEVER
            "90d" -> DAYS_90
            else -> DAYS_30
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
    val saving: Boolean = false,
    val error: String? = null,
) {
    val dirty: Boolean get() = content != originalContent
}

data class SettingsMemoryV2Config(
    val memoryEnabled: Boolean = true,
    val retention: SettingsMemoryV2Retention = SettingsMemoryV2Retention.DAYS_30,
    val dreamEnabled: Boolean = false,
    val dreamRequireL1Approval: Boolean = true,
    val syncEnabled: Boolean = false,
    val fileCount: Int = 0,
    val conflictCount: Int = 0,
)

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
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val h = arr.optJSONObject(i) ?: continue
                val path = h.optClean("path")
                if (path.isEmpty()) continue
                val excerpt = h.optClean("excerpt").ifEmpty { h.optClean("snippet") }
                val line = if (h.has("line") && !h.isNull("line")) h.optInt("line", -1).takeIf { it > 0 } else null
                add(SettingsMemoryV2SearchHit(path = path, line = line, excerpt = excerpt))
            }
        }
    }

    fun parseHistoryRuns(rawJson: String): List<SettingsMemoryV2HistoryRun> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val container = root.optJSONObject("memoryHistoryRuns")
            ?: root.optJSONObject("value")?.optJSONObject("memoryHistoryRuns")
            ?: root
        val arr = container.optJSONArray("runs")
            ?: container.optJSONArray("historyRuns")
            ?: root.optJSONArray("runs")
            ?: return emptyList()
        return buildList(arr.length()) {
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
                add(
                    SettingsMemoryV2HistoryRun(
                        runId = runId,
                        kind = r.optClean("kind").ifEmpty { "edit" },
                        at = r.optClean("at").ifEmpty { r.optClean("createdAt") },
                        deviceLabel = r.optClean("deviceLabel").ifEmpty { r.optClean("device") },
                        summary = r.optClean("summary").ifEmpty { "Memory updated" },
                        revertible = r.optBoolean("revertible", false),
                        revertedBy = r.optClean("revertedBy").ifEmpty { null },
                        files = files,
                    ),
                )
            }
        }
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
