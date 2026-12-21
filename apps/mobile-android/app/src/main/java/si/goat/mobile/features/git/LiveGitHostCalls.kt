package si.goat.mobile.features.git

import java.net.URLDecoder
import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Live [GitHostCalls] implementation over canonical GOAT 2 host RPCs (`git_status`, `list_refs`,
 * `git_run_action`, `git_pull`, `git_checkout_branch`, `git_create_branch`, `handoff_worktree`),
 * validating branch/worktree inputs through [RustWave2GitWriteStoreAdapter].
 */
internal class LiveGitHostCalls(
    private val runtime: LiveGoatCoreClientRuntime,
) : GitHostCalls {

    private data class DecodedThreadRoute(
        val targetEnvId: String,
        val remoteNodeId: String?,
        val rawThreadId: String,
    )

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun isAbsoluteWorkspacePath(path: String?): Boolean {
        val p = path?.trim().orEmpty()
        return p.isNotEmpty() && p != "." &&
            (p.startsWith("/") || (p.length >= 3 && p[0].isLetter() && p[1] == ':' && (p[2] == '\\' || p[2] == '/')))
    }

    private fun decodeThreadRoute(environmentId: String, threadId: String): DecodedThreadRoute {
        val parsed = HostScopedThreadId.parse(threadId, environmentId)
        val raw = parsed.threadId
        if (raw.startsWith(REMOTE_THREAD_PREFIX)) {
            val rest = raw.removePrefix(REMOTE_THREAD_PREFIX)
            val sep = rest.indexOf(':')
            if (sep in 1 until rest.lastIndex) {
                val decodedNode = runCatching { URLDecoder.decode(rest.substring(0, sep), "UTF-8") }
                    .getOrDefault(rest.substring(0, sep)).trim()
                val innerTid = rest.substring(sep + 1)
                if (decodedNode.isNotEmpty() && innerTid.isNotEmpty()) {
                    return DecodedThreadRoute(parsed.environmentId.ifBlank { decodedNode }, decodedNode, innerTid)
                }
            }
        }
        return DecodedThreadRoute(parsed.environmentId.ifBlank { environmentId }, null, raw)
    }

    private fun resolveTransportRoute(route: DecodedThreadRoute): Pair<String, JSONObject?> {
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(route.targetEnvId, route.remoteNodeId)
        return (transportEnv ?: route.targetEnvId) to machineRef
    }

    private fun resolveAbsoluteCwd(
        environmentId: String,
        threadId: String,
        route: DecodedThreadRoute,
        transportEnvId: String,
    ): String? {
        val scoped = HostScopedThreadId.format(route.targetEnvId, route.rawThreadId)
        val summary = runtime.workspaceFlow.value.threads.firstOrNull { t ->
            t.id == scoped || t.id == threadId ||
                (HostScopedThreadId.parse(t.id, t.environmentId).threadId == route.rawThreadId &&
                    (t.environmentId == route.targetEnvId || t.environmentId == environmentId || t.environmentId == route.remoteNodeId))
        }
        summary?.threadCwd?.trim()?.takeIf(::isAbsoluteWorkspacePath)?.let { return it }
        summary?.workspaceRoot?.trim()?.takeIf(::isAbsoluteWorkspacePath)?.let { return it }
        val envProjects = runtime.frames.projectsForEnvironment(route.targetEnvId).ifEmpty {
            if (route.remoteNodeId == null) runtime.frames.projectsForEnvironment(transportEnvId) else emptyList()
        }
        summary?.projectName?.takeIf { it.isNotBlank() }?.let { name ->
            envProjects.firstOrNull { it.title == name }?.workspaceRoot?.trim()?.takeIf(::isAbsoluteWorkspacePath)?.let { return it }
        }
        return envProjects.firstOrNull()?.workspaceRoot?.trim()?.takeIf(::isAbsoluteWorkspacePath)
    }

    private suspend fun <T> runGitRpc(
        environmentId: String,
        threadId: String,
        method: String,
        requireCwd: Boolean = true,
        buildParams: JSONObject.(rawTid: String, cwd: String?) -> Unit,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> {
        val route = decodeThreadRoute(environmentId, threadId)
        val (transportEnvId, machineRef) = resolveTransportRoute(route)
        val cwd = if (requireCwd) {
            resolveAbsoluteCwd(environmentId, threadId, route, transportEnvId)
                ?: return CoreValueResult.Failure("Workspace root is unavailable for this thread.", isUnavailable = false)
        } else {
            null
        }
        val params = JSONObject().apply {
            if (cwd != null) put("cwd", cwd)
            buildParams(route.rawThreadId, cwd)
            if (machineRef != null && !has("machine")) put("machine", machineRef)
        }
        return when (val res = runtime.performCanonicalRpc(transportEnvId, method, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(parse(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()))
        }
    }

    override suspend fun loadGitStatus(environmentId: String, threadId: String, refresh: Boolean): CoreValueResult<GitThreadStatusSnapshot> =
        runGitRpc(
            environmentId, threadId, METHOD_GIT_STATUS,
            buildParams = { rawTid, _ ->
                if (rawTid.isNotEmpty()) put("threadId", rawTid)
                put("includeBranchChanges", true)
                put("includePr", true)
                if (refresh) put("refreshUpstream", true)
            },
            parse = { outer ->
                if (outer.length() == 0) GitThreadStatusSnapshot(isRepo = false)
                else parseGitStatusObject(outer.optJSONObject("gitStatus") ?: outer.optJSONObject("status") ?: outer)
            },
        )

    override suspend fun listGitBranches(
        environmentId: String,
        threadId: String,
        cursor: Int?,
        limit: Int,
        refKind: GitRefKind,
        refresh: Boolean,
    ): CoreValueResult<GitBranchPage> = runGitRpc(
        environmentId, threadId, METHOD_LIST_REFS,
        buildParams = { rawTid, _ ->
            if (rawTid.isNotEmpty()) put("threadId", rawTid)
            cursor?.let { put("cursor", it) }
            put("limit", limit.coerceIn(1, 200))
            put("refKind", when (refKind) { GitRefKind.LOCAL -> "local"; GitRefKind.REMOTE -> "remote"; GitRefKind.ALL -> "all" })
            if (refresh) put("refresh", true)
        },
        parse = ::parseBranchPage,
    )

    override suspend fun runGitStackedAction(
        environmentId: String,
        threadId: String,
        request: GitStackedActionRequest,
    ): CoreValueResult<GitStackedActionOutcome> = runGitStackedActionWithPrOptions(environmentId, threadId, request)

    internal suspend fun runGitStackedActionWithPrOptions(
        environmentId: String,
        threadId: String,
        request: GitStackedActionRequest,
        prTitle: String? = null,
        prBody: String? = null,
        prBaseBranch: String? = null,
        prDraft: Boolean? = null,
    ): CoreValueResult<GitStackedActionOutcome> = runGitRpc(
        environmentId, threadId, METHOD_GIT_RUN_ACTION,
        buildParams = { rawTid, _ ->
            if (rawTid.isNotEmpty()) put("threadId", rawTid)
            put("action", request.action.wireValue)
            request.commitMessage?.trim()?.takeIf { it.isNotEmpty() }?.let { put("commitMessage", it) }
            if (request.featureBranch) put("featureBranch", true)
            request.filePaths?.takeIf { it.isNotEmpty() }?.let { put("filePaths", JSONArray(it)) }
            prTitle?.trim()?.takeIf { it.isNotEmpty() }?.let { put("prTitle", it) }
            prBody?.trim()?.takeIf { it.isNotEmpty() }?.let { put("prBody", it) }
            prBaseBranch?.trim()?.takeIf { it.isNotEmpty() }?.let { put("prBaseBranch", it) }
            prDraft?.let { put("prDraft", it) }
        },
        parse = { parseStackedActionOutcome(it, request) },
    )

    override suspend fun pullGitBranch(environmentId: String, threadId: String): CoreValueResult<GitPullOutcome> =
        runGitRpc(
            environmentId, threadId, METHOD_GIT_PULL,
            buildParams = { rawTid, _ -> if (rawTid.isNotEmpty()) put("threadId", rawTid) },
            parse = { outer ->
                val root = outer.optJSONObject("gitPull") ?: outer
                val statusStr = root.optString("status", "pulled").lowercase()
                val status = if ("skip" in statusStr || "up_to_date" in statusStr) {
                    GitPullOutcomeStatus.SKIPPED_UP_TO_DATE
                } else {
                    GitPullOutcomeStatus.PULLED
                }
                GitPullOutcome(
                    status = status,
                    refName = root.optString("refName").ifBlank { root.optString("branch", "") },
                    updatedStatus = unwrapStatus(outer, root, "statusSnapshot"),
                )
            },
        )

    override suspend fun switchGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
    ): CoreValueResult<GitBranchMutationOutcome> {
        RustWave2GitWriteStoreAdapter.validateGitBranchName(branchName).onFailure { err ->
            return CoreValueResult.Failure(err.message ?: "Invalid branch name.", isUnavailable = false)
        }
        return runGitRpc(
            environmentId, threadId, METHOD_GIT_CHECKOUT_BRANCH,
            buildParams = { rawTid, _ ->
                if (rawTid.isNotEmpty()) put("threadId", rawTid)
                put("branch", branchName)
            },
            parse = { outer ->
                val root = outer.optJSONObject("gitCheckoutBranch") ?: outer
                GitBranchMutationOutcome(root.optString("branch").ifBlank { branchName }, unwrapStatus(outer, root))
            },
        )
    }

    override suspend fun createGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
        switchRef: Boolean,
    ): CoreValueResult<GitBranchMutationOutcome> {
        RustWave2GitWriteStoreAdapter.validateGitBranchName(branchName).onFailure { err ->
            return CoreValueResult.Failure(err.message ?: "Invalid branch name.", isUnavailable = false)
        }
        return runGitRpc(
            environmentId, threadId, METHOD_GIT_CREATE_BRANCH,
            buildParams = { rawTid, _ ->
                if (rawTid.isNotEmpty()) put("threadId", rawTid)
                put("branch", branchName)
                put("checkout", switchRef)
            },
            parse = { outer ->
                val root = outer.optJSONObject("gitCreateBranch") ?: outer
                GitBranchMutationOutcome(root.optString("branch").ifBlank { branchName }, unwrapStatus(outer, root))
            },
        )
    }

    override suspend fun createGitWorktree(
        environmentId: String,
        threadId: String,
        baseBranch: String,
        newBranch: String,
    ): CoreValueResult<GitWorktreeMutationOutcome> {
        RustWave2GitWriteStoreAdapter.validateGitBranchName(newBranch).onFailure { err ->
            return CoreValueResult.Failure(err.message ?: "Invalid branch name.", isUnavailable = false)
        }
        return runGitRpc(
            environmentId, threadId, METHOD_HANDOFF_WORKTREE, requireCwd = false,
            buildParams = { rawTid, _ ->
                put("threadId", rawTid)
                put("branch", newBranch)
                if (baseBranch.isNotBlank()) put("baseRef", baseBranch)
            },
            parse = { outer ->
                val root = outer.optJSONObject("worktreeHandoff") ?: outer
                GitWorktreeMutationOutcome(
                    branchName = root.optString("branch").ifBlank { newBranch },
                    worktreePath = root.optString("worktreePath").ifBlank { root.optString("path", "") },
                    updatedStatus = unwrapStatus(outer, root),
                )
            },
        )
    }

    internal fun subscribeVcsStatus(environmentId: String, threadId: String): String? {
        val route = decodeThreadRoute(environmentId, threadId)
        val (transportEnvId, machineRef) = resolveTransportRoute(route)
        val cwd = resolveAbsoluteCwd(environmentId, threadId, route, transportEnvId) ?: return null
        val params = JSONObject().apply {
            put("cwd", cwd)
            if (route.rawThreadId.isNotEmpty()) put("threadId", route.rawThreadId)
            machineRef?.let { put("machine", it) }
        }
        return runtime.subscribeOnHostWithId("vcs:${route.targetEnvId}:${route.rawThreadId}", transportEnvId, TOPIC_SUBSCRIBE_VCS_STATUS, params)
    }

    private fun unwrapStatus(outer: JSONObject, root: JSONObject, key: String = "status"): GitThreadStatusSnapshot? =
        (root.optJSONObject(key) ?: outer.optJSONObject("gitStatus"))?.let(::parseGitStatusObject)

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
        val pr = obj.optJSONObject("pr")?.let { p ->
            p.optInt("number", 0).takeIf { it > 0 }?.let { num ->
                GitBranchPrInfo(num, p.optString("state", "open"), p.optString("url").ifBlank { null })
            }
        }
        val branch = obj.optString("refName").ifBlank { obj.optString("branch").ifBlank { null } }
        val scp = obj.optJSONObject("sourceControlProvider")
        val repoHost = obj.optString("repositoryHost").ifBlank {
            scp?.optString("host").orEmpty().ifBlank {
                scp?.optString("baseUrl").orEmpty().removePrefix("https://").removePrefix("http://").substringBefore('/').ifBlank { null }
            }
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
            hasWorkingTreeChanges = obj.optBoolean("hasWorkingTreeChanges", wt?.optBoolean("hasChanges", files.isNotEmpty()) ?: files.isNotEmpty()),
            workingTreeFiles = files,
            pr = pr,
            sourceControlProviderKind = parseSourceControlProviderKind(scp?.optString("kind")),
            cwd = obj.optString("cwd").ifBlank { null },
            worktreePath = obj.optString("worktreePath").ifBlank { wt?.optString("rootPath").orEmpty().ifBlank { null } },
            repositoryHost = repoHost,
            repositoryName = obj.optString("repositoryName").ifBlank { scp?.optString("repository").orEmpty().ifBlank { null } },
        )
    }

    private fun parseSourceControlProviderKind(raw: String?): GitSourceControlProviderKind =
        when (raw?.trim()?.lowercase()?.replace('-', '_')) {
            "github", null, "" -> GitSourceControlProviderKind.GITHUB
            "gitlab" -> GitSourceControlProviderKind.GITLAB
            "bitbucket" -> GitSourceControlProviderKind.BITBUCKET
            "forgejo", "gitea" -> GitSourceControlProviderKind.FORGEJO
            "azure_devops", "azuredevops" -> GitSourceControlProviderKind.AZURE_DEVOPS
            "gitcafe" -> GitSourceControlProviderKind.GITCAFE
            "cursor_origin", "cursororigin" -> GitSourceControlProviderKind.CURSOR_ORIGIN
            "default" -> GitSourceControlProviderKind.DEFAULT
            else -> GitSourceControlProviderKind.UNKNOWN
        }

    private fun parseBranchPage(outer: JSONObject): GitBranchPage {
        if (outer.length() == 0) return GitBranchPage(emptyList())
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
        return GitBranchPage(
            refs = refs,
            isRepo = root.optBoolean("isRepo", true),
            hasPrimaryRemote = root.optBoolean("hasPrimaryRemote", true),
            nextCursor = if (root.has("nextCursor") && !root.isNull("nextCursor")) root.optInt("nextCursor") else null,
            totalCount = root.optInt("totalCount", refs.size),
        )
    }

    private fun parseStackedActionOutcome(outer: JSONObject, request: GitStackedActionRequest): GitStackedActionOutcome {
        val root = outer.optJSONObject("gitAction") ?: outer
        val fallbackTitle = when (request.action) {
            GitStackedAction.COMMIT -> "Committed changes"
            GitStackedAction.PUSH -> "Pushed branch"
            GitStackedAction.CREATE_PR -> "Created pull request"
            GitStackedAction.COMMIT_PUSH -> "Committed and pushed"
            GitStackedAction.COMMIT_PUSH_PR -> "Committed, pushed, and created PR"
        }
        return GitStackedActionOutcome(
            toastTitle = root.optString("toastTitle").ifBlank { fallbackTitle },
            toastDescription = root.optString("toastDescription").ifBlank { root.optJSONObject("commit")?.optString("subject").orEmpty().ifBlank { null } },
            createdBranchName = root.optString("createdBranchName").ifBlank {
                root.optString("branchName").ifBlank { root.optJSONObject("branch")?.optString("name").orEmpty().ifBlank { null } }
            },
            prUrl = root.optString("prUrl").ifBlank { root.optJSONObject("pr")?.optString("url").orEmpty().ifBlank { null } },
            updatedStatus = unwrapStatus(outer, root),
        )
    }

    companion object {
        private const val REMOTE_THREAD_PREFIX = "goat2-remote:"
        const val TOPIC_SUBSCRIBE_VCS_STATUS = "subscribe_vcs_status"
        const val METHOD_GIT_STATUS = "git_status"
        const val METHOD_LIST_REFS = "list_refs"
        const val METHOD_GIT_RUN_ACTION = "git_run_action"
        const val METHOD_GIT_PULL = "git_pull"
        const val METHOD_GIT_CHECKOUT_BRANCH = "git_checkout_branch"
        const val METHOD_GIT_CREATE_BRANCH = "git_create_branch"
        const val METHOD_HANDOFF_WORKTREE = "handoff_worktree"
    }
}
