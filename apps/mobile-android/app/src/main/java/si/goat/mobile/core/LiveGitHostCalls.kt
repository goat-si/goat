package si.goat.mobile.core

import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

/**
 * Live [GitHostCalls] implementation over canonical GOAT 2 host RPCs (`git_status`, `list_refs`,
 * `git_run_action`, `git_pull`, `git_checkout_branch`, `git_create_branch`, `handoff_worktree`).
 */
internal class LiveGitHostCalls(
    private val runtime: LiveGoatCoreClientRuntime,
) : GitHostCalls {

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun resolveCwd(environmentId: String, threadId: String): String {
        val scoped = HostScopedThreadId.format(environmentId, HostScopedThreadId.parse(threadId, environmentId).threadId)
        val summary = runtime.workspaceFlow.value.threads.firstOrNull {
            it.id == scoped || it.id == threadId
        }
        return summary?.threadCwd?.takeIf { it.isNotBlank() }
            ?: summary?.workspaceRoot?.takeIf { it.isNotBlank() }
            ?: "."
    }

    private fun rawThreadId(environmentId: String, threadId: String): String =
        HostScopedThreadId.parse(threadId, environmentId).threadId

    override suspend fun loadGitStatus(
        environmentId: String,
        threadId: String,
        refresh: Boolean,
    ): CoreValueResult<GitThreadStatusSnapshot> {
        val rawTid = rawThreadId(environmentId, threadId)
        val params = JSONObject().apply {
            put("cwd", resolveCwd(environmentId, threadId))
            if (rawTid.isNotEmpty()) put("threadId", rawTid)
            put("includeBranchChanges", true)
            put("includePr", true)
            if (refresh) put("refreshUpstream", true)
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, METHOD_GIT_STATUS, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(parseGitStatus(res.value))
        }
    }

    override suspend fun listGitBranches(
        environmentId: String,
        threadId: String,
        cursor: Int?,
        limit: Int,
        refKind: GitRefKind,
        refresh: Boolean,
    ): CoreValueResult<GitBranchPage> {
        val rawTid = rawThreadId(environmentId, threadId)
        val params = JSONObject().apply {
            put("cwd", resolveCwd(environmentId, threadId))
            if (rawTid.isNotEmpty()) put("threadId", rawTid)
            cursor?.let { put("cursor", it) }
            put("limit", limit.coerceIn(1, 200))
            put(
                "refKind",
                when (refKind) {
                    GitRefKind.LOCAL -> "local"
                    GitRefKind.REMOTE -> "remote"
                    GitRefKind.ALL -> "all"
                },
            )
            if (refresh) put("refresh", true)
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, METHOD_LIST_REFS, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(parseBranchPage(res.value))
        }
    }

    override suspend fun runGitStackedAction(
        environmentId: String,
        threadId: String,
        request: GitStackedActionRequest,
    ): CoreValueResult<GitStackedActionOutcome> {
        val rawTid = rawThreadId(environmentId, threadId)
        val params = JSONObject().apply {
            put("cwd", resolveCwd(environmentId, threadId))
            if (rawTid.isNotEmpty()) put("threadId", rawTid)
            put("action", request.action.wireValue)
            request.commitMessage?.takeIf { it.isNotBlank() }?.let { put("commitMessage", it) }
            if (request.featureBranch) put("featureBranch", true)
            request.filePaths?.takeIf { it.isNotEmpty() }?.let { put("filePaths", JSONArray(it)) }
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, METHOD_GIT_RUN_ACTION, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(parseStackedActionOutcome(res.value, request))
        }
    }

    override suspend fun pullGitBranch(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<GitPullOutcome> {
        val rawTid = rawThreadId(environmentId, threadId)
        val params = JSONObject().apply {
            put("cwd", resolveCwd(environmentId, threadId))
            if (rawTid.isNotEmpty()) put("threadId", rawTid)
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, METHOD_GIT_PULL, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val outer = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val root = outer.optJSONObject("gitPull") ?: outer
                val statusStr = root.optString("status", "pulled").lowercase()
                val status = if (statusStr.contains("skip") || statusStr.contains("up_to_date")) {
                    GitPullOutcomeStatus.SKIPPED_UP_TO_DATE
                } else {
                    GitPullOutcomeStatus.PULLED
                }
                val refName = root.optString("refName").ifBlank { root.optString("branch", "") }
                val updated = (root.optJSONObject("statusSnapshot")
                    ?: outer.optJSONObject("gitStatus"))?.let { parseGitStatusObject(it) }
                CoreValueResult.Success(GitPullOutcome(status = status, refName = refName, updatedStatus = updated))
            }
        }
    }

    override suspend fun switchGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
    ): CoreValueResult<GitBranchMutationOutcome> {
        val rawTid = rawThreadId(environmentId, threadId)
        val params = JSONObject().apply {
            put("cwd", resolveCwd(environmentId, threadId))
            if (rawTid.isNotEmpty()) put("threadId", rawTid)
            put("branch", branchName)
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, METHOD_GIT_CHECKOUT_BRANCH, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val outer = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val root = outer.optJSONObject("gitCheckoutBranch") ?: outer
                val updated = (root.optJSONObject("status")
                    ?: outer.optJSONObject("gitStatus"))?.let { parseGitStatusObject(it) }
                CoreValueResult.Success(
                    GitBranchMutationOutcome(
                        refName = root.optString("branch").ifBlank { branchName },
                        updatedStatus = updated,
                    ),
                )
            }
        }
    }

    override suspend fun createGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
        switchRef: Boolean,
    ): CoreValueResult<GitBranchMutationOutcome> {
        val rawTid = rawThreadId(environmentId, threadId)
        val params = JSONObject().apply {
            put("cwd", resolveCwd(environmentId, threadId))
            if (rawTid.isNotEmpty()) put("threadId", rawTid)
            put("branch", branchName)
            put("checkout", switchRef)
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, METHOD_GIT_CREATE_BRANCH, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val outer = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val root = outer.optJSONObject("gitCreateBranch") ?: outer
                val updated = (root.optJSONObject("status")
                    ?: outer.optJSONObject("gitStatus"))?.let { parseGitStatusObject(it) }
                CoreValueResult.Success(
                    GitBranchMutationOutcome(
                        refName = root.optString("branch").ifBlank { branchName },
                        updatedStatus = updated,
                    ),
                )
            }
        }
    }

    override suspend fun createGitWorktree(
        environmentId: String,
        threadId: String,
        baseBranch: String,
        newBranch: String,
    ): CoreValueResult<GitWorktreeMutationOutcome> {
        val rawTid = rawThreadId(environmentId, threadId)
        val params = JSONObject().apply {
            put("threadId", rawTid)
            put("branch", newBranch)
            if (baseBranch.isNotBlank()) put("baseRef", baseBranch)
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, METHOD_HANDOFF_WORKTREE, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val outer = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val root = outer.optJSONObject("worktreeHandoff") ?: outer
                val path = root.optString("worktreePath").ifBlank { root.optString("path", "") }
                val updated = (root.optJSONObject("status")
                    ?: outer.optJSONObject("gitStatus"))?.let { parseGitStatusObject(it) }
                CoreValueResult.Success(
                    GitWorktreeMutationOutcome(
                        branchName = root.optString("branch").ifBlank { newBranch },
                        worktreePath = path,
                        updatedStatus = updated,
                    ),
                )
            }
        }
    }

    private fun parseGitStatus(raw: String): GitThreadStatusSnapshot {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return GitThreadStatusSnapshot(isRepo = false)
        return parseGitStatusObject(root.optJSONObject("gitStatus") ?: root.optJSONObject("status") ?: root)
    }

    private fun parseGitStatusObject(obj: JSONObject): GitThreadStatusSnapshot {
        val wt = obj.optJSONObject("workingTree")
        val filesArr = wt?.optJSONArray("files") ?: obj.optJSONArray("files") ?: JSONArray()
        val files = buildList(filesArr.length()) {
            for (i in 0 until filesArr.length()) {
                val f = filesArr.optJSONObject(i) ?: continue
                val path = f.optString("path").ifBlank { continue }
                add(GitChangedFile(path, f.optInt("insertions", 0), f.optInt("deletions", 0)))
            }
        }
        val prObj = obj.optJSONObject("pr")
        val pr = prObj?.let {
            val number = it.optInt("number", 0)
            if (number > 0) {
                GitBranchPrInfo(
                    number = number,
                    state = it.optString("state", "open"),
                    url = it.optString("url").ifBlank { null },
                )
            } else {
                null
            }
        }
        val branch = obj.optString("refName").ifBlank { obj.optString("branch").ifBlank { null } }
        val scp = obj.optJSONObject("sourceControlProvider")
        val repoHost = obj.optString("repositoryHost").ifBlank {
            scp?.optString("host").orEmpty().ifBlank { null }
        }
        val repoName = obj.optString("repositoryName").ifBlank {
            scp?.optString("repository").orEmpty().ifBlank { null }
        }
        return GitThreadStatusSnapshot(
            isRepo = obj.optBoolean("isRepo", true),
            refName = branch,
            threadBranch = obj.optString("threadBranch").ifBlank { branch },
            isDefaultRef = obj.optBoolean("isDefaultRef", obj.optBoolean("isDefaultBranch", false)),
            hasPrimaryRemote = obj.optBoolean("hasPrimaryRemote", obj.optBoolean("hasRemote", true)),
            hasUpstream = obj.optBoolean("hasUpstream", false),
            aheadCount = obj.optInt("aheadCount", obj.optInt("ahead", 0)),
            behindCount = obj.optInt("behindCount", obj.optInt("behind", 0)),
            aheadOfDefaultCount = if (obj.has("aheadOfDefaultCount") && !obj.isNull("aheadOfDefaultCount")) obj.optInt("aheadOfDefaultCount") else null,
            hasWorkingTreeChanges = obj.optBoolean(
                "hasWorkingTreeChanges",
                wt?.optBoolean("hasChanges", files.isNotEmpty()) ?: files.isNotEmpty(),
            ),
            workingTreeFiles = files,
            pr = pr,
            cwd = obj.optString("cwd").ifBlank { null },
            worktreePath = obj.optString("worktreePath").ifBlank { null },
            repositoryHost = repoHost,
            repositoryName = repoName,
        )
    }

    private fun parseBranchPage(raw: String): GitBranchPage {
        val outer = runCatching { JSONObject(raw) }.getOrNull() ?: return GitBranchPage(emptyList())
        val root = outer.optJSONObject("listRefs") ?: outer
        val arr = root.optJSONArray("refs") ?: root.optJSONArray("branches") ?: JSONArray()
        val refs = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val item = arr.optJSONObject(i) ?: continue
                val name = item.optString("name").ifBlank { continue }
                add(
                    GitBranchRef(
                        name = name,
                        current = item.optBoolean("current", false),
                        isDefault = item.optBoolean("isDefault", false),
                        isRemote = item.optBoolean("isRemote", false),
                        remoteName = item.optString("remoteName").ifBlank { null },
                        worktreePath = item.optString("worktreePath").ifBlank { null },
                    ),
                )
            }
        }
        val nextCursor = if (root.has("nextCursor") && !root.isNull("nextCursor")) root.optInt("nextCursor") else null
        return GitBranchPage(
            refs = refs,
            isRepo = root.optBoolean("isRepo", true),
            hasPrimaryRemote = root.optBoolean("hasPrimaryRemote", true),
            nextCursor = nextCursor,
            totalCount = root.optInt("totalCount", refs.size),
        )
    }

    private fun parseStackedActionOutcome(raw: String, request: GitStackedActionRequest): GitStackedActionOutcome {
        val outer = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val root = outer.optJSONObject("gitAction") ?: outer
        val fallbackTitle = when (request.action) {
            GitStackedAction.COMMIT -> "Committed changes"
            GitStackedAction.PUSH -> "Pushed branch"
            GitStackedAction.CREATE_PR -> "Created pull request"
            GitStackedAction.COMMIT_PUSH -> "Committed and pushed"
            GitStackedAction.COMMIT_PUSH_PR -> "Committed, pushed, and created PR"
        }
        val branchStep = root.optJSONObject("branch")
        val commitStep = root.optJSONObject("commit")
        val prStep = root.optJSONObject("pr")
        val createdBranch = root.optString("createdBranchName").ifBlank {
            root.optString("branchName").ifBlank {
                branchStep?.optString("name").orEmpty().ifBlank { null }
            }
        }
        val prUrl = root.optString("prUrl").ifBlank {
            prStep?.optString("url").orEmpty().ifBlank { null }
        }
        val toastDescription = root.optString("toastDescription").ifBlank {
            commitStep?.optString("subject").orEmpty().ifBlank { null }
        }
        return GitStackedActionOutcome(
            toastTitle = root.optString("toastTitle").ifBlank { fallbackTitle },
            toastDescription = toastDescription,
            createdBranchName = createdBranch,
            prUrl = prUrl,
            updatedStatus = (root.optJSONObject("status")
                ?: outer.optJSONObject("gitStatus"))?.let { parseGitStatusObject(it) },
        )
    }

    companion object {
        const val METHOD_GIT_STATUS = "git_status"
        const val METHOD_LIST_REFS = "list_refs"
        const val METHOD_GIT_RUN_ACTION = "git_run_action"
        const val METHOD_GIT_PULL = "git_pull"
        const val METHOD_GIT_CHECKOUT_BRANCH = "git_checkout_branch"
        const val METHOD_GIT_CREATE_BRANCH = "git_create_branch"
        const val METHOD_HANDOFF_WORKTREE = "handoff_worktree"
    }
}
