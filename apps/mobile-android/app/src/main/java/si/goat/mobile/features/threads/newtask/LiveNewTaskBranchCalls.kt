package si.goat.mobile.features.threads.newtask

import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskBranchPage
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.LiveGitHostCalls

/** The branches of a project on its computer: the list a draft chooses from, and the checkout of a Local draft. */
internal class LiveNewTaskBranchCalls(
    private val runtime: LiveGoatCoreClientRuntime,
    private val projectFolder: (environmentId: String, projectId: String) -> String?,
) {
    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    suspend fun load(environmentId: String, projectId: String, query: String, cursor: String?): CoreValueResult<NewTaskBranchPage> {
        val cwd = projectFolder(environmentId, projectId) ?: return CoreValueResult.Failure(FOLDER_NOT_LOADED)
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val params = JSONObject().put("cwd", cwd).put("limit", 100).apply {
            machineRef?.let { put("machine", it) }
            if (query.isNotBlank()) put("query", query)
            cursor?.toIntOrNull()?.let { put("cursor", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGitHostCalls.METHOD_LIST_REFS, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val payload = root.optJSONObject("listRefs") ?: root
                val arr = payload.optJSONArray("refs") ?: payload.optJSONArray("branches") ?: JSONArray()
                val branches = buildList(arr.length()) {
                    for (i in 0 until arr.length()) {
                        val b = arr.optJSONObject(i) ?: continue
                        val name = b.optString("name").ifBlank { continue }
                        add(
                            NewTaskBranch(
                                name, b.optBoolean("current", false), b.optBoolean("isDefault", false), b.optBoolean("isRemote", false),
                                if (b.isNull("worktreePath")) null else b.optString("worktreePath").ifBlank { null },
                            ),
                        )
                    }
                }
                CoreValueResult.Success(NewTaskBranchPage(branches, if (payload.isNull("nextCursor")) null else payload.optString("nextCursor").ifBlank { null }))
            }
        }
    }

    /** The branch the computer is on afterwards: for `origin/x` that is the local `x`, made to follow it. */
    suspend fun checkout(environmentId: String, projectId: String, branch: String): CoreValueResult<NewTaskBranch> {
        val cwd = projectFolder(environmentId, projectId) ?: return CoreValueResult.Failure(FOLDER_NOT_LOADED)
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val params = draftGitWrite(cwd, branch).apply { machineRef?.let { put("machine", it) } }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGitHostCalls.METHOD_GIT_CHECKOUT_BRANCH, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(currentBranch(res.value, "gitCheckoutBranch", branch))
        }
    }
}

internal const val FOLDER_NOT_LOADED = "Project workspace path is not loaded yet."

/** A Git write of a draft. The host refuses one that names neither a thread nor this intent (execute_10_16.rs:264). */
internal fun draftGitWrite(cwd: String, branch: String): JSONObject =
    JSONObject().put("cwd", cwd).put("branch", branch).put("cwdOnlyIntent", "local_draft")

/** The branch named in a `gitCheckoutBranch` or `gitCreateBranch` answer; [asked] when the answer names none. */
internal fun currentBranch(raw: String, answer: String, asked: String): NewTaskBranch {
    val root = runCatching { JSONObject(raw) }.getOrNull()
    val name = (root?.optJSONObject(answer) ?: root)?.let { if (it.isNull("branch")) "" else it.optString("branch") }.orEmpty().trim()
    return NewTaskBranch(name = name.ifEmpty { asked }, current = true)
}
