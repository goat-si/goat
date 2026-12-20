package si.goat.mobile.features.git

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject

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
