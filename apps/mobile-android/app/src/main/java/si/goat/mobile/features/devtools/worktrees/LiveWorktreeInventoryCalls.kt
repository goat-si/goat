package si.goat.mobile.features.devtools.worktrees

import java.net.URLDecoder
import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Live phone-allowed Worktree Inventory and Thread Workspace Status client
 * (`list_worktrees`, `get_thread_workspace_status`).
 * Strictly conforms to `crates/goat2-contracts/src/worktree_inventory.rs` and `storage_cleanup.rs`.
 */
internal class LiveWorktreeInventoryCalls(
    private val runtime: LiveGoatCoreClientRuntime,
) : WorktreeInventoryHostCalls {

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun isAbsolutePath(path: String): Boolean {
        val p = path.trim()
        return p.isNotEmpty() && p != "." &&
            (p.startsWith("/") || (p.length >= 3 && p[0].isLetter() && p[1] == ':' && (p[2] == '\\' || p[2] == '/')))
    }

    /**
     * Scan worktrees on a paired host (`list_worktrees`).
     * `ClientFrame::ListWorktrees` has no `machine` field: phones connect 1-hop directly to the target host.
     */
    override suspend fun listWorktrees(
        environmentId: String?,
        repoPath: String?,
    ): CoreValueResult<WorktreeInventory> {
        val cleanRepo = repoPath?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanRepo != null) {
            if (cleanRepo.length > MAX_PATH_UTF16) {
                return CoreValueResult.Failure("Repository path exceeds $MAX_PATH_UTF16 characters.", isUnavailable = false)
            }
            if (!isAbsolutePath(cleanRepo)) {
                return CoreValueResult.Failure("Repository path must be absolute.", isUnavailable = false)
            }
        }
        val params = JSONObject().apply {
            cleanRepo?.let { put("repo", it) }
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, METHOD_LIST_WORKTREES, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                parseWorktreeInventory(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()),
            )
        }
    }

    /** Inspect one thread's worktree workspace state (`get_thread_workspace_status`). */
    override suspend fun getThreadWorkspaceStatus(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<ThreadWorkspaceStatus> {
        val parsed = HostScopedThreadId.parse(threadId.trim(), environmentId)
        var targetEnv = parsed.environmentId.ifBlank { environmentId }
        var remoteNodeId: String? = null
        var rawTid = parsed.threadId.trim()
        if (rawTid.startsWith(REMOTE_THREAD_PREFIX)) {
            val rest = rawTid.removePrefix(REMOTE_THREAD_PREFIX)
            val sep = rest.indexOf(':')
            if (sep in 1 until rest.lastIndex) {
                val decoded = runCatching { URLDecoder.decode(rest.substring(0, sep), "UTF-8") }
                    .getOrDefault(rest.substring(0, sep)).trim()
                val inner = rest.substring(sep + 1)
                if (decoded.isNotEmpty() && inner.isNotEmpty()) {
                    remoteNodeId = decoded
                    rawTid = inner
                    if (targetEnv.isBlank()) targetEnv = decoded
                }
            }
        }
        if (rawTid.isEmpty()) {
            return CoreValueResult.Failure("Thread ID is required for get_thread_workspace_status.", isUnavailable = false)
        }
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(targetEnv, remoteNodeId)
        val params = JSONObject().apply {
            put("threadId", rawTid)
            machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv ?: targetEnv, METHOD_GET_THREAD_WORKSPACE_STATUS, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                parseThreadWorkspaceStatus(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject(), rawTid),
            )
        }
    }

    private fun parseWorktreeInventory(root: JSONObject): WorktreeInventory {
        val payload = root.optJSONObject("worktreeInventory") ?: root
        val wtArr = payload.optJSONArray("worktrees") ?: JSONArray()
        val worktrees = buildList(wtArr.length()) {
            for (i in 0 until wtArr.length()) {
                val obj = wtArr.optJSONObject(i) ?: continue
                val path = obj.optString("path").trim()
                if (path.isEmpty()) continue
                add(
                    WorktreeInventoryRow(
                        path = path,
                        repository = obj.optString("repository"),
                        branch = obj.optNullable("branch"),
                        main = obj.optBoolean("main", false),
                        missing = obj.optBoolean("missing", false),
                        managed = obj.optBoolean("managed", false),
                        threads = parseThreads(obj.optJSONArray("threads")),
                        dirtyCount = obj.optNullableInt("dirtyCount"),
                        aheadCount = obj.optNullableInt("aheadCount"),
                        projectId = obj.optNullable("projectId"),
                        sizeBytes = obj.optNullableLong("sizeBytes"),
                        lastUsedAt = obj.optNullable("lastUsedAt"),
                        cleanup = obj.optJSONObject("cleanup")?.let { c ->
                            WorktreeInventoryCleanup(
                                planned = c.optBoolean("planned", false),
                                reason = c.optString("reason"),
                            )
                        },
                        buildArtifacts = obj.optJSONObject("buildArtifacts")?.let { ba ->
                            WorktreeBuildArtifacts(
                                folders = ba.optJSONArray("folders").toStringList(),
                                bytes = ba.optNullableLong("bytes"),
                                dsymCount = ba.optInt("dsymCount", 0),
                            )
                        },
                    ),
                )
            }
        }
        val snapArr = payload.optJSONArray("snapshots") ?: JSONArray()
        val snapshots = buildList(snapArr.length()) {
            for (i in 0 until snapArr.length()) {
                val obj = snapArr.optJSONObject(i) ?: continue
                val snap = parseSnapshot(obj) ?: continue
                add(WorktreeSnapshotRow(snapshot = snap, restoredAt = obj.optNullable("restoredAt")))
            }
        }
        return WorktreeInventory(
            worktrees = worktrees,
            snapshots = snapshots,
            truncated = payload.optBoolean("truncated", false),
        )
    }

    private fun parseThreads(arr: JSONArray?): List<WorktreeInventoryThread> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val tid = obj.optString("threadId").trim()
                if (tid.isEmpty()) continue
                add(
                    WorktreeInventoryThread(
                        threadId = tid,
                        title = obj.optString("title"),
                        status = obj.optString("status"),
                        archived = obj.optBoolean("archived", false),
                        busy = obj.optBoolean("busy", false),
                    ),
                )
            }
        }
    }

    private fun parseSnapshot(obj: JSONObject?): WorktreeSnapshot? {
        if (obj == null) return null
        val tid = obj.optString("threadId").trim()
        val wtPath = obj.optString("worktreePath").trim()
        if (tid.isEmpty() && wtPath.isEmpty()) return null
        return WorktreeSnapshot(
            threadId = tid,
            worktreePath = wtPath,
            branch = obj.optNullable("branch"),
            baseRef = obj.optNullable("baseRef"),
            headSha = obj.optString("headSha"),
            snapshotRef = obj.optString("snapshotRef"),
            snapshotSha = obj.optString("snapshotSha"),
            createdAt = obj.optString("createdAt"),
            reason = obj.optString("reason"),
        )
    }

    private fun parseThreadWorkspaceStatus(root: JSONObject, fallbackThreadId: String): ThreadWorkspaceStatus {
        val payload = root.optJSONObject("threadWorkspaceStatus") ?: root
        return ThreadWorkspaceStatus(
            threadId = payload.optString("threadId").ifBlank { fallbackThreadId },
            state = ThreadWorkspaceState.fromWire(payload.optString("state")),
            worktreePath = payload.optNullable("worktreePath"),
            branch = payload.optNullable("branch"),
            snapshot = parseSnapshot(payload.optJSONObject("snapshot")),
            setupIncomplete = if (payload.has("setupIncomplete") && !payload.isNull("setupIncomplete")) {
                payload.optBoolean("setupIncomplete")
            } else {
                null
            },
            recreatable = if (payload.has("recreatable") && !payload.isNull("recreatable")) {
                payload.optBoolean("recreatable")
            } else {
                null
            },
        )
    }

    private fun JSONObject.optNullable(key: String): String? =
        if (!has(key) || isNull(key)) null else optString(key).trim().takeIf { it.isNotEmpty() }

    private fun JSONObject.optNullableInt(key: String): Int? =
        if (!has(key) || isNull(key)) null else optInt(key)

    private fun JSONObject.optNullableLong(key: String): Long? =
        if (!has(key) || isNull(key)) null else optLong(key)

    private fun JSONArray?.toStringList(): List<String> {
        if (this == null) return emptyList()
        return buildList(length()) {
            for (i in 0 until length()) optString(i).trim().takeIf { it.isNotEmpty() }?.let(::add)
        }
    }

    companion object {
        private const val REMOTE_THREAD_PREFIX = "goat2-remote:"
        const val METHOD_LIST_WORKTREES = "list_worktrees"
        const val METHOD_GET_THREAD_WORKSPACE_STATUS = "get_thread_workspace_status"
        const val MAX_PATH_UTF16 = 4096
    }
}
