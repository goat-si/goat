package si.goat.mobile.features.pullrequests.data

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject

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

    fun acceptFrame(environmentId: String, frame: JSONObject): Boolean {
        PullRequestLiveSubscriptionDecoder.decodePullRequestRefreshes(frame)?.let { ev ->
            _refreshEpochByEnv.update { it + (environmentId to ev.epoch) }
            return true
        }
        PullRequestLiveSubscriptionDecoder.decodePullRequestChanged(frame)?.let { ev ->
            val key = "${ev.host}:${ev.repository}#${ev.number}"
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
