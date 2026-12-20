package si.goat.mobile.core

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.pullrequests.data.PullRequestAction
import si.goat.mobile.features.pullrequests.data.PullRequestActionInput
import si.goat.mobile.features.pullrequests.data.PullRequestActivity
import si.goat.mobile.features.pullrequests.data.PullRequestActor
import si.goat.mobile.features.pullrequests.data.PullRequestBaseComparison
import si.goat.mobile.features.pullrequests.data.PullRequestCapabilities
import si.goat.mobile.features.pullrequests.data.PullRequestChangeBreakdown
import si.goat.mobile.features.pullrequests.data.PullRequestCheck
import si.goat.mobile.features.pullrequests.data.PullRequestCheckStatus
import si.goat.mobile.features.pullrequests.data.PullRequestChecksState
import si.goat.mobile.features.pullrequests.data.PullRequestComment
import si.goat.mobile.features.pullrequests.data.PullRequestCommentKind
import si.goat.mobile.features.pullrequests.data.PullRequestCommit
import si.goat.mobile.features.pullrequests.data.PullRequestCoreCalls
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestDiffInput
import si.goat.mobile.features.pullrequests.data.PullRequestDiffResult
import si.goat.mobile.features.pullrequests.data.PullRequestDiffRevision
import si.goat.mobile.features.pullrequests.data.PullRequestDiffSide
import si.goat.mobile.features.pullrequests.data.PullRequestDiffStat
import si.goat.mobile.features.pullrequests.data.PullRequestEditCapabilities
import si.goat.mobile.features.pullrequests.data.PullRequestEditableCommentKind
import si.goat.mobile.features.pullrequests.data.PullRequestEnvironment
import si.goat.mobile.features.pullrequests.data.PullRequestFileViewed
import si.goat.mobile.features.pullrequests.data.PullRequestFileViewedChange
import si.goat.mobile.features.pullrequests.data.PullRequestFileViewedState
import si.goat.mobile.features.pullrequests.data.PullRequestFilesViewedResult
import si.goat.mobile.features.pullrequests.data.PullRequestFilterOptions
import si.goat.mobile.features.pullrequests.data.PullRequestFilterOptionsInput
import si.goat.mobile.features.pullrequests.data.PullRequestLabel
import si.goat.mobile.features.pullrequests.data.PullRequestLabelCandidate
import si.goat.mobile.features.pullrequests.data.PullRequestLabelCandidateList
import si.goat.mobile.features.pullrequests.data.PullRequestLinkedThread
import si.goat.mobile.features.pullrequests.data.PullRequestListEntry
import si.goat.mobile.features.pullrequests.data.PullRequestListInput
import si.goat.mobile.features.pullrequests.data.PullRequestListProjectError
import si.goat.mobile.features.pullrequests.data.PullRequestListResult
import si.goat.mobile.features.pullrequests.data.PullRequestMergeMethod
import si.goat.mobile.features.pullrequests.data.PullRequestMergeability
import si.goat.mobile.features.pullrequests.data.PullRequestProviderSummary
import si.goat.mobile.features.pullrequests.data.PullRequestReaction
import si.goat.mobile.features.pullrequests.data.PullRequestReactionContent
import si.goat.mobile.features.pullrequests.data.PullRequestReactionInput
import si.goat.mobile.features.pullrequests.data.PullRequestRef
import si.goat.mobile.features.pullrequests.data.PullRequestReviewCapabilities
import si.goat.mobile.features.pullrequests.data.PullRequestReviewDecision
import si.goat.mobile.features.pullrequests.data.PullRequestReviewGuideResult
import si.goat.mobile.features.pullrequests.data.PullRequestReviewPosition
import si.goat.mobile.features.pullrequests.data.PullRequestReviewThread
import si.goat.mobile.features.pullrequests.data.PullRequestReviewVerdict
import si.goat.mobile.features.pullrequests.data.PullRequestReviewerCapabilities
import si.goat.mobile.features.pullrequests.data.PullRequestReviewerCandidate
import si.goat.mobile.features.pullrequests.data.PullRequestReviewerCandidateList
import si.goat.mobile.features.pullrequests.data.PullRequestReviewerKind
import si.goat.mobile.features.pullrequests.data.PullRequestStack
import si.goat.mobile.features.pullrequests.data.PullRequestState
import si.goat.mobile.features.pullrequests.data.PullRequestSubmitReviewInput
import si.goat.mobile.features.pullrequests.data.PullRequestThreadComment
import si.goat.mobile.features.pullrequests.data.PullRequestThreadCommentsResult
import si.goat.mobile.features.pullrequests.data.PullRequestUpdateInput
import si.goat.mobile.features.pullrequests.data.PullRequestUpdateMethod
import si.goat.mobile.features.pullrequests.data.PullRequestViewerPermissions
import si.goat.mobile.features.pullrequests.data.ThreadPullRequestLink
import si.goat.mobile.features.pullrequests.data.ThreadPullRequestLinkSource
import si.goat.mobile.features.pullrequests.data.ThreadPullRequestSnapshot
import java.net.URLDecoder
import java.util.UUID

/**
 * Live 34-method [PullRequestCoreCalls] implementation over canonical GOAT 2 `pull_request_*` and
 * `*_thread_pull_request` host RPCs (`packages/contracts-rs/schema/ClientFrame.schema.json`).
 */
internal class LivePullRequestCoreCalls(
    private val runtime: LiveGoatCoreClientRuntime,
) : PullRequestCoreCalls {

    private data class ProjectTarget(
        val id: String,
        val title: String,
        val workspaceRoot: String,
    )

    internal data class PullRequestDeploymentSummary(
        val id: Long,
        val environment: String,
        val state: String?,
        val environmentUrl: String?,
    )

    internal data class PullRequestCheckLogResult(
        val log: String?,
        val detail: String?,
    )

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun isAbsolutePath(path: String?): Boolean {
        val p = path?.trim().orEmpty()
        if (p.isEmpty() || p == ".") return false
        return p.startsWith("/") || (p.length >= 3 && p[0].isLetter() && p[1] == ':' && (p[2] == '\\' || p[2] == '/'))
    }

    private fun isValidAuthorHandle(raw: String): Boolean {
        if (raw.isEmpty() || raw.length > 39) return false
        if (raw.startsWith('-') || raw.endsWith('-') || "--" in raw) return false
        return raw.all { it.isLetterOrDigit() || it == '-' }
    }

    private fun isValidRepositorySlug(raw: String): Boolean {
        val parts = raw.split('/')
        return parts.size >= 2 && parts.all { it.isNotBlank() && !it.any(Char::isWhitespace) }
    }

    private fun inferProviderFromHost(host: String?): String {
        val normalized = host?.trim()?.lowercase().orEmpty()
        return when {
            "gitlab" in normalized -> "gitlab"
            "bitbucket" in normalized -> "bitbucket"
            "forgejo" in normalized || "gitea" in normalized -> "forgejo"
            else -> "github"
        }
    }

    private fun refJson(ref: PullRequestRef): JSONObject {
        require(ref.number > 0) { "Pull request number must be positive." }
        require(isValidRepositorySlug(ref.repository)) { "Pull request repository is invalid." }
        return JSONObject().apply {
            put("host", ref.host?.trim()?.takeIf { it.isNotEmpty() } ?: "github.com")
            put("repository", ref.repository.trim())
            put("number", ref.number)
        }
    }

    private fun registeredProjects(environmentId: String): List<ProjectTarget> {
        val direct = runtime.frames.projectsForEnvironment(environmentId)
            .mapNotNull { proj ->
                val root = proj.workspaceRoot.trim().takeIf(::isAbsolutePath) ?: return@mapNotNull null
                ProjectTarget(proj.id, proj.title.ifBlank { root.substringAfterLast('/') }, root)
            }
        if (direct.isNotEmpty()) return direct
        // Also discover roots from cached threads on fleet peers when project frames are not duplicated per peer.
        val seen = LinkedHashMap<String, ProjectTarget>()
        for (thread in runtime.workspaceFlow.value.threads) {
            if (thread.environmentId != environmentId) continue
            val root = (thread.workspaceRoot ?: thread.threadCwd)?.trim()?.takeIf(::isAbsolutePath) ?: continue
            val title = thread.projectName.ifBlank { root.substringAfterLast('/') }
            if (root !in seen) {
                seen[root] = ProjectTarget(root, title, root)
            }
        }
        return seen.values.toList()
    }

    private fun projectCwdOrNull(environmentId: String, projectId: String): String? {
        val projects = registeredProjects(environmentId)
        val exact = projects.firstOrNull { it.id == projectId }?.workspaceRoot
        if (exact != null) return exact
        if (isAbsolutePath(projectId)) return projectId.trim()
        return projects.firstOrNull()?.workspaceRoot
    }

    private fun decodeThreadId(environmentId: String, threadId: String): Pair<String, String> {
        val parsed = HostScopedThreadId.parse(threadId, environmentId)
        val raw = parsed.threadId
        if (raw.startsWith(REMOTE_THREAD_PREFIX)) {
            val rest = raw.removePrefix(REMOTE_THREAD_PREFIX)
            val sep = rest.indexOf(':')
            if (sep > 0 && sep < rest.lastIndex) {
                val nodeId = runCatching { URLDecoder.decode(rest.substring(0, sep), "UTF-8") }
                    .getOrDefault(rest.substring(0, sep))
                    .trim()
                val innerTid = rest.substring(sep + 1)
                if (nodeId.isNotEmpty() && innerTid.isNotEmpty()) return nodeId to innerTid
            }
        }
        return parsed.environmentId.ifBlank { environmentId } to raw
    }

    private suspend inline fun <T> rpc(
        environmentId: String,
        method: String,
        params: JSONObject,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> {
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val targetEnv = transportEnv ?: environmentId
        if (machineRef != null && !params.has("machine")) {
            params.put("machine", machineRef)
        }
        return when (val res = runtime.performCanonicalRpc(targetEnv, method, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                parse(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()),
            )
        }
    }

    private suspend fun unitRpc(environmentId: String, method: String, params: JSONObject): CoreValueResult<Unit> =
        rpc(environmentId, method, params) { Unit }

    override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> {
        val hosts = runtime.workspaceFlow.value.hosts
        val envs = hosts.map { host ->
            PullRequestEnvironment(
                id = host.id,
                name = host.name,
                connected = host.isOnline || runtime.isConnected(host.id),
                canWriteSourceControl = true,
                canOperate = true,
                canWatch = true,
                linksThreads = true,
                // S7-09: GOAT 2 WS has no review guide RPC yet; never advertise dead review guides.
                reviewGuidesEnabled = false,
                // P0-24: phone_policy.rs marks link/unlink_thread_pull_request LocalUiOnly on phones.
                canManageThreadLinks = false,
            )
        }
        return CoreValueResult.Success(envs)
    }

    override suspend fun listPullRequests(
        environmentId: String,
        input: PullRequestListInput,
    ): CoreValueResult<PullRequestListResult> {
        val allProjects = registeredProjects(environmentId)
        val requestedIds = when {
            !input.projectId.isNullOrBlank() -> listOf(input.projectId.trim())
            !input.projectIds.isNullOrEmpty() -> input.projectIds.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
            else -> null
        }
        val targets = mutableListOf<ProjectTarget>()
        val errors = mutableListOf<PullRequestListProjectError>()
        if (requestedIds == null) {
            targets.addAll(allProjects)
        } else {
            for (pid in requestedIds) {
                val found = allProjects.firstOrNull { it.id == pid }
                if (found != null) {
                    targets.add(found)
                } else if (isAbsolutePath(pid)) {
                    targets.add(ProjectTarget(pid, pid.substringAfterLast('/'), pid))
                } else {
                    errors.add(PullRequestListProjectError(pid, "Unknown project", "The project workspace root is unknown."))
                }
            }
        }
        if (targets.isEmpty()) {
            return CoreValueResult.Success(
                PullRequestListResult(
                    viewers = emptyMap(),
                    providers = emptyList(),
                    entries = emptyList(),
                    errors = errors,
                    truncated = false,
                    nextCursors = emptyMap(),
                ),
            )
        }

        val entries = mutableListOf<PullRequestListEntry>()
        val viewers = LinkedHashMap<String, String>()
        val providersByHost = LinkedHashMap<String, MutableSet<String>>()
        val providerKindByHost = LinkedHashMap<String, String>()
        val nextCursors = LinkedHashMap<String, String>()
        var truncated = false
        var firstFailure: CoreValueResult.Failure? = null
        var succeeded = 0

        val normalizedAuthor = input.filters?.author?.trim()?.takeIf(::isValidAuthorHandle)
        val flatLabels = input.filters?.labels
            ?.flatten()
            ?.map { it.trim() }
            ?.filter { it.isNotEmpty() && it.length <= 100 }
            ?.distinct()
            ?.take(10)
            ?.takeIf { it.isNotEmpty() }

        for (target in targets) {
            val cursorObj = input.cursors?.get(target.id)?.let { rawCursor ->
                runCatching { JSONObject(rawCursor) }.getOrNull()
            }
            val params = JSONObject().apply {
                put("cwd", target.workspaceRoot)
                put("state", input.state.wire)
                put("involvement", input.involvement?.wire ?: "all")
                put("limit", (input.limit ?: 50).coerceIn(1, 50))
                input.host?.trim()?.takeIf { it.isNotEmpty() }?.let { put("host", it) }
                input.query?.trim()?.takeIf { it.isNotEmpty() }?.let { put("query", it) }
                normalizedAuthor?.let { put("author", it) }
                input.filters?.review?.let { put("review", it.wire) }
                input.filters?.checks?.let { put("checks", it.wire) }
                if (input.filters?.draft != null) put("draft", input.filters.draft.wire == "only")
                flatLabels?.let { put("labels", JSONArray(it)) }
                cursorObj?.let { put("cursor", it) }
            }
            when (val res = rpc(environmentId, "pull_request_list", params) { it }) {
                is CoreValueResult.Failure -> {
                    if (firstFailure == null) firstFailure = res
                    errors.add(PullRequestListProjectError(target.id, target.title, res.message))
                }
                is CoreValueResult.Success -> {
                    succeeded += 1
                    val root = res.value
                    val payload = root.optJSONObject("pullRequestList") ?: root
                    val viewer = payload.optString("viewer").takeIf { !payload.isNull("viewer") && it.isNotBlank() }
                    val payloadHost = payload.optString("host").takeIf { !payload.isNull("host") && it.isNotBlank() }
                    if (viewer != null && payloadHost != null) viewers[payloadHost] = viewer
                    val arr = payload.optJSONArray("items")
                        ?: payload.optJSONArray("entries")
                        ?: payload.optJSONArray("pullRequests")
                        ?: JSONArray()
                    for (i in 0 until arr.length()) {
                        val obj = arr.optJSONObject(i) ?: continue
                        val entry = parseEntry(
                            obj = obj,
                            parent = payload,
                            defaultProjectId = target.id,
                            defaultProjectTitle = target.title,
                        )
                        entries.add(entry)
                        providersByHost.getOrPut(entry.host) { LinkedHashSet() }.add(target.id)
                        providerKindByHost.putIfAbsent(entry.host, entry.provider)
                    }
                    if (payload.optBoolean("truncated", false)) truncated = true
                    val nextCursorObj = payload.optJSONObject("nextCursor")
                    val nextCursorStr = nextCursorObj?.toString()
                        ?: payload.optString("nextCursor").takeIf { !payload.isNull("nextCursor") && it.isNotBlank() }
                    if (nextCursorStr != null) {
                        nextCursors[target.id] = nextCursorStr
                    }
                }
            }
        }
        if (succeeded == 0 && firstFailure != null && entries.isEmpty()) {
            return firstFailure
        }
        val providers = providersByHost.map { (host, projectIds) ->
            PullRequestProviderSummary(
                host = host,
                kind = providerKindByHost[host] ?: inferProviderFromHost(host),
                searchesOnHost = true,
                projectCount = projectIds.size,
                configured = true,
                detail = null,
                projectIds = projectIds.toList(),
            )
        }
        return CoreValueResult.Success(
            PullRequestListResult(
                viewers = viewers,
                providers = providers,
                entries = entries,
                errors = errors,
                truncated = truncated,
                nextCursors = nextCursors,
            ),
        )
    }

    override suspend fun loadPullRequestListStats(
        environmentId: String,
        refs: List<PullRequestRef>,
    ): CoreValueResult<List<PullRequestDiffStat>> {
        if (refs.isEmpty()) return CoreValueResult.Success(emptyList())
        val stats = mutableListOf<PullRequestDiffStat>()
        for (ref in refs) {
            val cwd = projectCwdOrNull(environmentId, ref.projectId) ?: continue
            val params = JSONObject().apply {
                put("cwd", cwd)
                put("pullRequest", refJson(ref))
                put("includeDetail", false)
            }
            val res = rpc(environmentId, "pull_request_get", params) { root ->
                val detailObj = root.optJSONObject("pullRequestDetail")
                val summaryObj = detailObj?.optJSONObject("summary")
                    ?: root.optJSONObject("pullRequest")
                    ?: detailObj
                    ?: root
                val additions = summaryObj.optInt("additions", -1)
                val deletions = summaryObj.optInt("deletions", -1)
                if (additions >= 0 && deletions >= 0) {
                    PullRequestDiffStat(ref.projectId, ref.repository, ref.number, additions, deletions, ref.host)
                } else {
                    null
                }
            }
            if (res is CoreValueResult.Success && res.value != null) {
                stats.add(res.value)
            }
        }
        return CoreValueResult.Success(stats)
    }

    override suspend fun loadPullRequestFilterOptions(
        environmentId: String,
        input: PullRequestFilterOptionsInput,
    ): CoreValueResult<PullRequestFilterOptions> {
        val cwd = input.projectId?.let { projectCwdOrNull(environmentId, it) }
            ?: input.projectIds?.firstNotNullOfOrNull { projectCwdOrNull(environmentId, it) }
            ?: registeredProjects(environmentId).firstOrNull()?.workspaceRoot
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val repos = input.repository?.trim()?.takeIf(::isValidRepositorySlug)?.let { listOf(it) }
        val params = JSONObject().apply {
            put("cwd", cwd)
            // P0-24 / S7-02: Rust closed_pr_search rejects relation="all" without repositories/organizations.
            put("relation", if (repos != null) "all" else "involved")
            put("state", "all")
            put("limit", 50)
            input.host?.trim()?.takeIf { it.isNotEmpty() }?.let { put("host", it) }
            repos?.let { put("repositories", JSONArray(it)) }
            input.query?.trim()?.takeIf { it.isNotEmpty() }?.let { put("query", it) }
        }
        return rpc(environmentId, "pull_request_search", params) { root ->
            val payload = root.optJSONObject("pullRequestSearch") ?: root
            val explicitLabels = parseLabels(payload.optJSONArray("labels"))
            val explicitAuthors = parseActors(payload.optJSONArray("authors"))
            val itemsArr = payload.optJSONArray("items") ?: payload.optJSONArray("pullRequests")
            val labels = if (explicitLabels.isNotEmpty() || itemsArr == null) {
                explicitLabels
            } else {
                val seen = LinkedHashMap<String, PullRequestLabel>()
                for (i in 0 until itemsArr.length()) {
                    val item = itemsArr.optJSONObject(i) ?: continue
                    for (lbl in parseLabels(item.optJSONArray("labels"))) {
                        seen.putIfAbsent(lbl.name.lowercase(), lbl)
                    }
                }
                seen.values.toList()
            }
            val authors = if (explicitAuthors.isNotEmpty() || itemsArr == null) {
                explicitAuthors
            } else {
                val seen = LinkedHashMap<String, PullRequestActor>()
                for (i in 0 until itemsArr.length()) {
                    val actor = itemsArr.optJSONObject(i)?.optJSONObject("author")?.let(::parseActor) ?: continue
                    if (actor.login.isNotBlank()) seen.putIfAbsent(actor.login.lowercase(), actor)
                }
                seen.values.toList()
            }
            PullRequestFilterOptions(
                labels = labels,
                authors = authors,
                truncated = payload.optBoolean("truncated", false),
            )
        }
    }

    override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", refJson(ref))
            put("includeDetail", true)
        }
        val detailRes = rpc(ref.environmentId, "pull_request_get", params) { parseDetail(it, ref) }
        if (detailRes !is CoreValueResult.Success) return detailRes
        // S7-06: Hydrate real capabilities + viewerPermissions from pull_request_capabilities.
        val capsParams = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", refJson(ref))
        }
        val capsRes = rpc(ref.environmentId, "pull_request_capabilities", capsParams) { root ->
            root.optJSONObject("pullRequestCapabilities") ?: root
        }
        return if (capsRes is CoreValueResult.Success) {
            CoreValueResult.Success(applyCapabilitiesPayload(detailRes.value, capsRes.value))
        } else {
            detailRes
        }
    }

    override suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", refJson(ref))
        }
        return rpc(ref.environmentId, "pull_request_timeline", params) { root ->
            val payload = root.optJSONObject("pullRequestTimeline") ?: root
            val commentsArr = payload.optJSONArray("comments") ?: JSONArray()
            val comments = buildList(commentsArr.length()) {
                for (i in 0 until commentsArr.length()) {
                    val c = commentsArr.optJSONObject(i) ?: continue
                    add(
                        PullRequestComment(
                            id = c.optString("id"),
                            kind = parseCommentKind(c.optString("kind")),
                            author = c.optJSONObject("author")?.let(::parseActor),
                            body = c.optString("body"),
                            createdAt = c.optString("createdAt"),
                            url = c.optString("url").takeUnless { c.isNull("url") }?.ifBlank { null },
                            path = c.optString("path").takeUnless { c.isNull("path") }?.ifBlank { null },
                            reviewState = c.optString("reviewState").takeUnless { c.isNull("reviewState") }?.ifBlank { null },
                            editedAt = c.optString("editedAt").takeUnless { c.isNull("editedAt") }?.ifBlank { null },
                            reactions = parseReactions(c.optJSONArray("reactions")),
                            canEdit = if (c.has("canEdit") && !c.isNull("canEdit")) c.optBoolean("canEdit") else null,
                        ),
                    )
                }
            }
            val reviewThreads = parseReviewThreads(payload.optJSONArray("reviewThreads"), isOverview = false)
            val overviewThreads = parseReviewThreads(payload.optJSONArray("overviewThreads"), isOverview = true)
            val commitsArr = payload.optJSONArray("commits") ?: JSONArray()
            val commits = buildList(commitsArr.length()) {
                for (i in 0 until commitsArr.length()) {
                    val cm = commitsArr.optJSONObject(i) ?: continue
                    add(
                        PullRequestCommit(
                            oid = cm.optString("oid").ifBlank { cm.optString("sha") },
                            messageHeadline = cm.optString("messageHeadline").ifBlank { cm.optString("message") },
                            committedDate = cm.optString("committedDate"),
                            additions = if (cm.has("additions") && !cm.isNull("additions")) cm.optInt("additions") else null,
                            deletions = if (cm.has("deletions") && !cm.isNull("deletions")) cm.optInt("deletions") else null,
                            authors = parseActors(cm.optJSONArray("authors")),
                        ),
                    )
                }
            }
            PullRequestActivity(
                comments = comments,
                commentCount = payload.optInt("commentCount", comments.size),
                commentsTruncated = payload.optBoolean("commentsTruncated", false),
                reviewThreads = reviewThreads,
                commits = commits,
                overviewThreads = overviewThreads,
                reviewThreadsTruncated = payload.optBoolean("reviewThreadsTruncated", false),
                reactions = parseReactions(payload.optJSONArray("reactions")),
                author = payload.optJSONObject("author")?.let(::parseActor),
                reviewers = if (payload.has("reviewers") && !payload.isNull("reviewers")) {
                    parseActors(payload.optJSONArray("reviewers"))
                } else {
                    null
                },
            )
        }
    }

    override suspend fun loadPullRequestChecks(ref: PullRequestRef): CoreValueResult<List<PullRequestCheck>> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        // S7-05: Primary source is pull_request_get (detail.checks covers commit statuses + Actions + 3rd party CI).
        val detailParams = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", refJson(ref))
            put("includeDetail", true)
            put("refresh", true)
        }
        val detailChecks = rpc(ref.environmentId, "pull_request_get", detailParams) { root ->
            val detailObj = root.optJSONObject("pullRequestDetail") ?: root.optJSONObject("pullRequest") ?: root
            parseChecks(detailObj.optJSONArray("checks") ?: root.optJSONArray("checks"))
        }
        if (detailChecks is CoreValueResult.Success && detailChecks.value.isNotEmpty()) {
            return detailChecks
        }
        val runsParams = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", refJson(ref))
            put("includeWorkflows", true)
        }
        val workflowChecks = rpc(ref.environmentId, "pull_request_workflow_runs", runsParams) { root ->
            val payload = root.optJSONObject("pullRequestWorkflowRuns")
                ?: root.optJSONObject("pullRequestDetail")
                ?: root
            parseChecks(payload.optJSONArray("checks") ?: payload.optJSONArray("runs"))
        }
        return when {
            workflowChecks is CoreValueResult.Success && workflowChecks.value.isNotEmpty() -> workflowChecks
            detailChecks is CoreValueResult.Success -> detailChecks
            else -> workflowChecks
        }
    }

    override suspend fun loadPullRequestStack(ref: PullRequestRef): CoreValueResult<PullRequestStack?> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", refJson(ref))
            put("includeDetail", true)
        }
        return rpc(ref.environmentId, "pull_request_get", params) { root ->
            val detail = root.optJSONObject("pullRequestDetail") ?: root.optJSONObject("pullRequest") ?: root
            val stackObj = detail.optJSONObject("stack") ?: root.optJSONObject("stack") ?: return@rpc null
            val layersArr = stackObj.optJSONArray("layers") ?: JSONArray()
            val layers = buildList(layersArr.length()) {
                for (i in 0 until layersArr.length()) {
                    val l = layersArr.optJSONObject(i) ?: continue
                    add(
                        PullRequestStack.Layer(
                            number = l.optInt("number"),
                            headBranch = l.optString("headBranch"),
                            state = parseState(l.optString("state")),
                            title = l.optString("title").ifBlank { null },
                            isDraft = l.optBoolean("isDraft", false),
                            headSha = l.optString("headSha").ifBlank { null },
                        ),
                    )
                }
            }
            PullRequestStack(
                id = stackObj.optString("id"),
                number = stackObj.optInt("number", ref.number),
                url = stackObj.optString("url"),
                base = stackObj.optString("base", "main"),
                layers = layers,
            )
        }
    }

    override suspend fun loadPullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> =
        CoreValueResult.Success(PullRequestReviewGuideResult(guide = null, run = null, currentHeadSha = null))

    override suspend fun generatePullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> =
        CoreValueResult.Success(PullRequestReviewGuideResult(guide = null, run = null, currentHeadSha = null))

    override suspend fun loadPullRequestThreadComments(
        ref: PullRequestRef,
        threadId: String,
        cursor: String,
    ): CoreValueResult<PullRequestThreadCommentsResult> = when (val activity = loadPullRequestActivity(ref)) {
        is CoreValueResult.Failure -> activity
        is CoreValueResult.Success -> {
            val found = activity.value.conversationThreads.firstOrNull { it.id == threadId }
            val next = found?.nextCommentsCursor?.takeIf { it != cursor }
            CoreValueResult.Success(PullRequestThreadCommentsResult(found?.comments.orEmpty(), nextCursor = next))
        }
    }

    override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> {
        val cwd = projectCwdOrNull(input.ref.environmentId, input.ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", refJson(input.ref))
            input.cursor?.takeIf { it.isNotBlank() }?.let { put("cursor", it) }
            input.commit?.takeIf { it.isNotBlank() }?.let { put("commit", it) }
            input.path?.takeIf { it.isNotBlank() }?.let { put("path", it) }
        }
        return rpc(input.ref.environmentId, "pull_request_diff", params) { root ->
            val payload = root.optJSONObject("pullRequestDiff") ?: root
            val revObj = payload.optJSONObject("revision")
            PullRequestDiffResult(
                patch = payload.optString("patch"),
                truncated = payload.optBoolean("truncated", false),
                nextCursor = if (payload.isNull("nextCursor")) null else payload.optString("nextCursor").ifBlank { null },
                revision = revObj?.let {
                    PullRequestDiffRevision(
                        if (it.isNull("baseSha")) null else it.optString("baseSha").ifBlank { null },
                        it.optString("headSha"),
                    )
                },
            )
        }
    }

    override suspend fun loadPullRequestFilesViewed(ref: PullRequestRef): CoreValueResult<PullRequestFilesViewedResult> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", refJson(ref))
        }
        return rpc(ref.environmentId, "pull_request_viewed_files", params) { root ->
            val payload = root.optJSONObject("pullRequestViewedFiles") ?: root
            val arr = payload.optJSONArray("files") ?: JSONArray()
            val files = buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val f = arr.optJSONObject(i) ?: continue
                    val state = PullRequestFileViewedState.entries.firstOrNull {
                        it.wire.equals(f.optString("state"), true)
                    } ?: if (f.optBoolean("viewed", false)) PullRequestFileViewedState.VIEWED else PullRequestFileViewedState.UNVIEWED
                    add(PullRequestFileViewed(f.optString("path"), state))
                }
            }
            PullRequestFilesViewedResult(files = files, truncated = payload.optBoolean("truncated", false))
        }
    }

    override suspend fun setPullRequestFilesViewed(
        ref: PullRequestRef,
        files: List<PullRequestFileViewedChange>,
    ): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        for (change in files) {
            val params = JSONObject().apply {
                put("cwd", cwd)
                put("pullRequest", refJson(ref))
                put(
                    "input",
                    JSONObject().apply {
                        put("path", change.path)
                        put("viewed", change.viewed)
                    },
                )
            }
            val res = unitRpc(ref.environmentId, "pull_request_set_file_viewed", params)
            if (res is CoreValueResult.Failure) return res
        }
        return CoreValueResult.Success(Unit)
    }

    override suspend fun loadPullRequestChangeBreakdown(ref: PullRequestRef): CoreValueResult<PullRequestChangeBreakdown?> =
        CoreValueResult.Success(null)

    override suspend fun runPullRequestAction(input: PullRequestActionInput): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(input.ref.environmentId, input.ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", refJson(input.ref))
            put(
                "input",
                JSONObject().apply {
                    put("action", input.action.wire)
                    input.headSha?.takeIf { it.isNotBlank() }?.let { put("headSha", it) }
                    input.mergeMethod?.let { put("mergeMethod", it.wire) }
                    input.updateMethod?.let { put("updateMethod", it.wire) }
                },
            )
        }
        return unitRpc(input.ref.environmentId, "pull_request_run_action", params)
    }

    override suspend fun updatePullRequest(input: PullRequestUpdateInput): CoreValueResult<Unit> =
        updatePullRequestWithBase(input, baseBranch = null)

    internal suspend fun updatePullRequestWithBase(
        input: PullRequestUpdateInput,
        baseBranch: String?,
    ): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(input.ref.environmentId, input.ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", refJson(input.ref))
            put(
                "input",
                JSONObject().apply {
                    input.title?.let { put("title", it) }
                    input.body?.let { put("body", it) }
                    input.maintainerCanModify?.let { put("maintainerCanModify", it) }
                    baseBranch?.trim()?.takeIf { it.isNotEmpty() }?.let { put("baseRefName", it) }
                },
            )
        }
        return unitRpc(input.ref.environmentId, "pull_request_update", params)
    }

    override suspend fun commentOnPullRequest(ref: PullRequestRef, body: String): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        return unitRpc(
            ref.environmentId,
            "pull_request_comment",
            JSONObject()
                .put("cwd", cwd)
                .put("pullRequest", refJson(ref))
                .put("input", JSONObject().put("body", body)),
        )
    }

    override suspend fun updatePullRequestComment(
        ref: PullRequestRef,
        commentId: String,
        kind: PullRequestEditableCommentKind,
        body: String,
    ): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        return unitRpc(
            ref.environmentId,
            "pull_request_update_comment",
            JSONObject()
                .put("cwd", cwd)
                .put("pullRequest", refJson(ref))
                .put("input", JSONObject().put("commentId", commentId).put("kind", kind.wire).put("body", body)),
        )
    }

    override suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(input.ref.environmentId, input.ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val commentsArr = JSONArray()
        for (draft in input.comments) {
            commentsArr.put(
                JSONObject().apply {
                    put("path", draft.path)
                    put("body", draft.body)
                    draft.oldPath?.takeIf { it.isNotBlank() }?.let { put("oldPath", it) }
                    put("position", reviewPositionJson(draft.position))
                    draft.startPosition?.let { put("startPosition", reviewPositionJson(it)) }
                },
            )
        }
        val params = JSONObject()
            .put("cwd", cwd)
            .put("pullRequest", refJson(input.ref))
            .put(
                "input",
                JSONObject().apply {
                    put("verdict", input.verdict.wire)
                    put("body", input.body)
                    put("comments", commentsArr)
                    input.expectedHeadSha?.takeIf { it.isNotBlank() }?.let { put("expectedHeadSha", it) }
                },
            )
        return unitRpc(input.ref.environmentId, "pull_request_submit_review", params)
    }

    private fun reviewPositionJson(pos: PullRequestReviewPosition): JSONObject = when (pos) {
        is PullRequestReviewPosition.Added ->
            JSONObject().put("kind", "added").put("newLine", pos.newLine)
        is PullRequestReviewPosition.Deleted ->
            JSONObject().put("kind", "deleted").put("oldLine", pos.oldLine)
        is PullRequestReviewPosition.Context ->
            JSONObject()
                .put("kind", "context")
                .put("oldLine", pos.oldLine)
                .put("newLine", pos.newLine)
                .put("side", pos.side.wire)
    }

    override suspend fun replyToPullRequestThread(ref: PullRequestRef, threadId: String, body: String): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        return unitRpc(
            ref.environmentId,
            "pull_request_reply_thread",
            JSONObject()
                .put("cwd", cwd)
                .put("pullRequest", refJson(ref))
                .put("input", JSONObject().put("threadId", threadId).put("body", body)),
        )
    }

    override suspend fun setPullRequestThreadResolution(
        ref: PullRequestRef,
        threadId: String,
        resolved: Boolean,
    ): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        return unitRpc(
            ref.environmentId,
            "pull_request_set_thread_resolution",
            JSONObject()
                .put("cwd", cwd)
                .put("pullRequest", refJson(ref))
                .put("input", JSONObject().put("threadId", threadId).put("resolved", resolved)),
        )
    }

    override suspend fun setPullRequestReaction(input: PullRequestReactionInput): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(input.ref.environmentId, input.ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        return unitRpc(
            input.ref.environmentId,
            "pull_request_set_reaction",
            JSONObject()
                .put("cwd", cwd)
                .put("pullRequest", refJson(input.ref))
                .put(
                    "input",
                    JSONObject().apply {
                        put("content", input.content.wire)
                        put("reacted", input.reacted)
                        input.subjectId?.takeIf { it.isNotBlank() }?.let { put("subjectId", it) }
                    },
                ),
        )
    }

    override suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?): CoreValueResult<Unit> {
        if (ref != null) {
            val cwd = projectCwdOrNull(environmentId, ref.projectId)
                ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
            val params = JSONObject()
                .put("cwd", cwd)
                .put("pullRequest", refJson(ref))
                .put("refresh", true)
            return unitRpc(environmentId, "pull_request_get", params)
        }
        val projects = registeredProjects(environmentId)
        if (projects.isEmpty()) return CoreValueResult.Success(Unit)
        var lastError: CoreValueResult.Failure? = null
        var succeeded = 0
        for (project in projects) {
            val params = JSONObject()
                .put("cwd", project.workspaceRoot)
                .put("state", "all")
                .put("involvement", "all")
                .put("limit", 1)
                .put("refresh", true)
            when (val res = unitRpc(environmentId, "pull_request_list", params)) {
                is CoreValueResult.Success -> succeeded += 1
                is CoreValueResult.Failure -> lastError = res
            }
        }
        return if (succeeded > 0 || lastError == null) CoreValueResult.Success(Unit) else lastError
    }

    override suspend fun loadPullRequestReviewerCandidates(
        ref: PullRequestRef,
        query: String?,
    ): CoreValueResult<PullRequestReviewerCandidateList> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject()
            .put("cwd", cwd)
            .put("pullRequest", refJson(ref))
            .put("input", JSONObject().apply { query?.trim()?.takeIf { it.isNotEmpty() }?.let { put("query", it) } })
        return rpc(ref.environmentId, "pull_request_reviewer_candidates", params) { root ->
            val payload = root.optJSONObject("pullRequestReviewerCandidates") ?: root
            val arr = payload.optJSONArray("candidates") ?: JSONArray()
            val list = buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val c = arr.optJSONObject(i) ?: continue
                    val kind = if (c.optString("kind").equals("team", true)) PullRequestReviewerKind.TEAM else PullRequestReviewerKind.USER
                    add(
                        PullRequestReviewerCandidate(
                            id = c.optString("id").ifBlank { c.optString("login") },
                            kind = kind,
                            login = c.optString("login"),
                            name = c.optString("name").ifBlank { null },
                            avatarUrl = c.optString("avatarUrl").ifBlank { null },
                            isRequested = c.optBoolean("isRequested", false),
                        ),
                    )
                }
            }
            PullRequestReviewerCandidateList(list, payload.optBoolean("truncated", false))
        }
    }

    override suspend fun requestPullRequestReviewers(
        ref: PullRequestRef,
        reviewers: List<PullRequestReviewerCandidate>,
        requested: Boolean,
    ): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val arr = JSONArray()
        reviewers.forEach { r -> arr.put(JSONObject().put("id", r.id).put("kind", r.kind.wire)) }
        return unitRpc(
            ref.environmentId,
            "pull_request_request_reviewers",
            JSONObject()
                .put("cwd", cwd)
                .put("pullRequest", refJson(ref))
                .put("input", JSONObject().put("reviewers", arr).put("requested", requested)),
        )
    }

    override suspend fun loadPullRequestLabelCandidates(ref: PullRequestRef): CoreValueResult<PullRequestLabelCandidateList> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject()
            .put("cwd", cwd)
            .put("pullRequest", refJson(ref))
            .put("input", JSONObject())
        return rpc(ref.environmentId, "pull_request_label_candidates", params) { root ->
            val payload = root.optJSONObject("pullRequestLabelCandidates") ?: root
            val arr = payload.optJSONArray("candidates") ?: JSONArray()
            val list = buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val c = arr.optJSONObject(i) ?: continue
                    add(
                        PullRequestLabelCandidate(
                            name = c.optString("name"),
                            color = c.optString("color").ifBlank { null },
                            description = c.optString("description").ifBlank { null },
                            isApplied = c.optBoolean("isApplied", false),
                        ),
                    )
                }
            }
            PullRequestLabelCandidateList(list, payload.optBoolean("truncated", false))
        }
    }

    override suspend fun setPullRequestLabels(ref: PullRequestRef, labels: List<String>, applied: Boolean): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        return unitRpc(
            ref.environmentId,
            "pull_request_set_labels",
            JSONObject()
                .put("cwd", cwd)
                .put("pullRequest", refJson(ref))
                .put("input", JSONObject().put("labels", JSONArray(labels)).put("applied", applied)),
        )
    }

    override suspend fun loadPullRequestLinkedThreads(ref: PullRequestRef): CoreValueResult<List<PullRequestLinkedThread>> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject()
            .put("cwd", cwd)
            .put("pullRequest", refJson(ref))
        return rpc(ref.environmentId, "pull_request_linked_threads", params) { root ->
            val payload = root.optJSONObject("pullRequestLinkedThreads") ?: root
            val arr = payload.optJSONArray("threads") ?: JSONArray()
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val t = arr.optJSONObject(i) ?: continue
                    add(
                        PullRequestLinkedThread(
                            id = t.optString("id"),
                            projectId = t.optString("projectId", ref.projectId),
                            title = t.optString("title"),
                            archivedAt = if (t.isNull("archivedAt")) null else t.optString("archivedAt").ifBlank { null },
                            settled = t.optBoolean("settled", false),
                        ),
                    )
                }
            }
        }
    }

    // S7-11: Additional host-supported PR RPCs (deployments, check logs, workflow rerun/cancel, assignees, milestone)

    internal suspend fun loadPullRequestDeployments(ref: PullRequestRef): CoreValueResult<List<PullRequestDeploymentSummary>> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject()
            .put("cwd", cwd)
            .put("pullRequest", refJson(ref))
        return rpc(ref.environmentId, "pull_request_deployments", params) { root ->
            val payload = root.optJSONObject("pullRequestDeployments") ?: root
            val arr = payload.optJSONArray("deployments") ?: JSONArray()
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val d = arr.optJSONObject(i) ?: continue
                    add(
                        PullRequestDeploymentSummary(
                            id = d.optLong("id", 0L),
                            environment = d.optString("environment"),
                            state = d.optString("state").takeUnless { d.isNull("state") }?.ifBlank { null },
                            environmentUrl = d.optString("environmentUrl").takeUnless { d.isNull("environmentUrl") }?.ifBlank { null },
                        ),
                    )
                }
            }
        }
    }

    internal suspend fun loadPullRequestCheckLog(ref: PullRequestRef, checkUrl: String): CoreValueResult<PullRequestCheckLogResult> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject()
            .put("cwd", cwd)
            .put("pullRequest", refJson(ref))
            .put("checkUrl", checkUrl)
        return rpc(ref.environmentId, "pull_request_check_log", params) { root ->
            val payload = root.optJSONObject("pullRequestCheckLog") ?: root
            PullRequestCheckLogResult(
                log = payload.optString("log").takeUnless { payload.isNull("log") }?.ifBlank { null },
                detail = payload.optString("detail").takeUnless { payload.isNull("detail") }?.ifBlank { null },
            )
        }
    }

    internal suspend fun setPullRequestAssignees(
        ref: PullRequestRef,
        assignees: List<String>,
        assigned: Boolean,
    ): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        return unitRpc(
            ref.environmentId,
            "pull_request_set_assignees",
            JSONObject()
                .put("cwd", cwd)
                .put("pullRequest", refJson(ref))
                .put("input", JSONObject().put("assignees", JSONArray(assignees)).put("assigned", assigned)),
        )
    }

    internal suspend fun setPullRequestMilestone(ref: PullRequestRef, milestoneNumber: Int?): CoreValueResult<Unit> {
        val cwd = projectCwdOrNull(ref.environmentId, ref.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        if (milestoneNumber != null && milestoneNumber <= 0) {
            return CoreValueResult.Failure("Milestone number must be positive.", isUnavailable = false)
        }
        val inputObj = JSONObject().apply {
            if (milestoneNumber != null) put("milestone", milestoneNumber) else put("milestone", JSONObject.NULL)
        }
        return unitRpc(
            ref.environmentId,
            "pull_request_set_milestone",
            JSONObject()
                .put("cwd", cwd)
                .put("pullRequest", refJson(ref))
                .put("input", inputObj),
        )
    }

    override suspend fun loadThreadPullRequests(environmentId: String, threadId: String): CoreValueResult<List<ThreadPullRequestLink>> {
        val (targetEnvId, rawTid) = decodeThreadId(environmentId, threadId)
        val params = JSONObject().put("threadId", rawTid)
        val fallbackProjectId = resolveThreadProjectId(targetEnvId, rawTid)
        return rpc(targetEnvId, "thread_pull_request", params) { root ->
            val payload = root.optJSONObject("threadPullRequest") ?: root
            val arr = payload.optJSONArray("pullRequests")
                ?: payload.optJSONArray("links")
                ?: payload.optJSONObject("pullRequest")?.let { JSONArray().put(it) }
                ?: JSONArray()
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val l = arr.optJSONObject(i) ?: continue
                    val snapObj = l.optJSONObject("snapshot")
                    val sourceObj = snapObj ?: l
                    val hasSummary = snapObj != null ||
                        sourceObj.optString("title").isNotBlank() ||
                        sourceObj.has("state")
                    val snapshot = if (hasSummary) {
                        ThreadPullRequestSnapshot(
                            title = sourceObj.optString("title"),
                            state = parseState(sourceObj.optString("state")),
                            isDraft = sourceObj.optBoolean("isDraft", false),
                            author = sourceObj.optJSONObject("author")?.let(::parseActor),
                            additions = sourceObj.optInt("additions", 0),
                            deletions = sourceObj.optInt("deletions", 0),
                            updatedAt = sourceObj.optString("updatedAt").takeUnless { sourceObj.isNull("updatedAt") }?.ifBlank { null },
                            checksState = parseChecksState(sourceObj.optString("checksState")),
                            reviewDecision = parseReviewDecision(sourceObj.optString("reviewDecision")),
                            mergeability = parseMergeability(sourceObj.optString("mergeability")),
                        )
                    } else {
                        null
                    }
                    val host = l.optString("host").ifBlank { "github.com" }
                    val provider = l.optString("provider").ifBlank { inferProviderFromHost(host) }
                    val projectId = l.optString("projectId").takeUnless { l.isNull("projectId") }?.ifBlank { null }
                        ?: fallbackProjectId
                    add(
                        ThreadPullRequestLink(
                            url = l.optString("url"),
                            provider = provider,
                            repository = l.optString("repository"),
                            number = l.optInt("number"),
                            projectId = projectId,
                            source = when (l.optString("source").lowercase()) {
                                "stack" -> ThreadPullRequestLinkSource.STACK
                                "detected", "branch" -> ThreadPullRequestLinkSource.DETECTED
                                else -> ThreadPullRequestLinkSource.MANUAL
                            },
                            watching = l.optBoolean("watching", false),
                            snapshot = snapshot,
                        ),
                    )
                }
            }
        }
    }

    private fun resolveThreadProjectId(environmentId: String, rawThreadId: String): String? {
        val scoped = HostScopedThreadId.format(environmentId, rawThreadId)
        val thread = runtime.workspaceFlow.value.threads.firstOrNull {
            it.id == scoped ||
                (it.environmentId == environmentId && HostScopedThreadId.parse(it.id, environmentId).threadId == rawThreadId)
        }
        val projects = registeredProjects(environmentId)
        val threadRoot = (thread?.workspaceRoot ?: thread?.threadCwd)?.trim()
        if (!threadRoot.isNullOrEmpty()) {
            projects.firstOrNull { it.workspaceRoot == threadRoot }?.id?.let { return it }
        }
        val projectName = thread?.projectName?.takeIf { it.isNotBlank() }
        if (projectName != null) {
            projects.firstOrNull { it.title == projectName }?.id?.let { return it }
        }
        return projects.firstOrNull()?.id
    }

    override suspend fun linkThreadPullRequest(environmentId: String, threadId: String, input: String): CoreValueResult<Unit> =
        // P0-24: crates/goat2-host-ws/src/ws/phone_policy.rs:832 marks link_thread_pull_request LocalUiOnly.
        CoreValueResult.Failure(
            "Linking pull requests manually is only available on the computer hosting GOAT.",
            isUnavailable = false,
        )

    override suspend fun unlinkThreadPullRequest(environmentId: String, threadId: String, url: String): CoreValueResult<Unit> =
        // P0-24: crates/goat2-host-ws/src/ws/phone_policy.rs:833 marks unlink_thread_pull_request LocalUiOnly.
        CoreValueResult.Failure(
            "Unlinking pull requests manually is only available on the computer hosting GOAT.",
            isUnavailable = false,
        )

    override suspend fun setThreadPullRequestWatch(
        environmentId: String,
        threadId: String,
        url: String,
        watching: Boolean,
    ): CoreValueResult<Unit> {
        val (targetEnvId, rawTid) = decodeThreadId(environmentId, threadId)
        val parsedRef = parsePrRefFromUrl(url)
            ?: return CoreValueResult.Failure("Pull request URL is invalid.", isUnavailable = false)
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("url", url.trim())
            .put("pullRequest", parsedRef)
            .put("watching", watching)
        return unitRpc(targetEnvId, "watch_thread_pull_request", params)
    }

    internal fun parsePrRefFromUrl(input: String): JSONObject? {
        val trimmed = input.trim()
        // Rust closed_forge.rs valid_pr_url strictly requires https:// (rejects http://).
        if (!trimmed.startsWith("https://", ignoreCase = true)) {
            return null
        }
        val match = PR_URL_REGEX.find(trimmed) ?: return null
        val host = match.groupValues[1].trim()
        val repository = match.groupValues[2].trim().trimEnd('/')
        val number = match.groupValues[3].toIntOrNull() ?: return null
        if (host.isEmpty() || !isValidRepositorySlug(repository) || number <= 0) return null
        return JSONObject()
            .put("host", host)
            .put("repository", repository)
            .put("number", number)
    }

    private fun parseEntry(
        obj: JSONObject,
        parent: JSONObject? = null,
        defaultProjectId: String = "",
        defaultProjectTitle: String = "",
    ): PullRequestListEntry {
        val host = obj.optString("host").ifBlank { parent?.optString("host").orEmpty().ifBlank { "github.com" } }
        val provider = obj.optString("provider").ifBlank { inferProviderFromHost(host) }
        return PullRequestListEntry(
            provider = provider,
            host = host,
            projectId = obj.optString("projectId").ifBlank { defaultProjectId },
            projectTitle = obj.optString("projectTitle").ifBlank { defaultProjectTitle },
            repository = obj.optString("repository").ifBlank { parent?.optString("repository").orEmpty() },
            number = obj.optInt("number"),
            title = obj.optString("title"),
            url = obj.optString("url"),
            author = obj.optJSONObject("author")?.let(::parseActor),
            headBranch = obj.optString("headBranch"),
            baseBranch = obj.optString("baseBranch", "main"),
            state = parseState(obj.optString("state")),
            isDraft = obj.optBoolean("isDraft", false),
            mergeability = parseMergeability(obj.optString("mergeability")),
            additions = obj.optInt("additions", 0),
            deletions = obj.optInt("deletions", 0),
            createdAt = obj.optString("createdAt").ifBlank { obj.optString("updatedAt") },
            updatedAt = obj.optString("updatedAt"),
            viewerReviewRequested = obj.optBoolean("viewerReviewRequested", false),
            labels = parseLabels(obj.optJSONArray("labels")),
            reviewDecision = parseReviewDecision(obj.optString("reviewDecision")),
            checksState = parseChecksState(obj.optString("checksState")),
            rebaseRequired = obj.optBoolean("rebaseRequired", false),
        )
    }

    private fun parseDetail(root: JSONObject, ref: PullRequestRef): PullRequestDetail {
        val detailObj = root.optJSONObject("pullRequestDetail")
        val summaryObj = detailObj?.optJSONObject("summary")
            ?: root.optJSONObject("pullRequest")
            ?: root.optJSONObject("detail")
            ?: detailObj
            ?: root
        val metaObj = detailObj ?: summaryObj
        fun pickString(key: String, default: String = ""): String =
            summaryObj.optString(key).takeIf { !summaryObj.isNull(key) && it.isNotBlank() }
                ?: metaObj.optString(key).takeIf { !metaObj.isNull(key) && it.isNotBlank() }
                ?: default
        fun pickInt(key: String, default: Int = 0): Int = when {
            summaryObj.has(key) && !summaryObj.isNull(key) -> summaryObj.optInt(key, default)
            metaObj.has(key) && !metaObj.isNull(key) -> metaObj.optInt(key, default)
            else -> default
        }
        fun pickBoolean(key: String, default: Boolean = false): Boolean = when {
            summaryObj.has(key) && !summaryObj.isNull(key) -> summaryObj.optBoolean(key, default)
            metaObj.has(key) && !metaObj.isNull(key) -> metaObj.optBoolean(key, default)
            else -> default
        }
        // Conservative baseline until pull_request_capabilities refines permissions.
        val baselineCaps = PullRequestCapabilities(
            diff = true,
            comment = true,
            actions = listOf(PullRequestAction.MERGE, PullRequestAction.CLOSE, PullRequestAction.REOPEN),
            mergeMethods = listOf(PullRequestMergeMethod.SQUASH, PullRequestMergeMethod.MERGE, PullRequestMergeMethod.REBASE),
            search = true,
            review = PullRequestReviewCapabilities(true, true, true, true, PullRequestReviewVerdict.entries),
            reviewers = PullRequestReviewerCapabilities(true, true, true),
            edit = PullRequestEditCapabilities(true, true),
            viewedFiles = true,
            reactions = true,
            labels = true,
        )
        val baselinePerms = PullRequestViewerPermissions(
            actions = emptyList(),
            comment = true,
            resolve = false,
            verdicts = listOf(PullRequestReviewVerdict.COMMENT),
            requestReviewers = false,
            labels = false,
            editChangeRequest = false,
        )
        val host = pickString("host", ref.host ?: "github.com")
        val provider = pickString("provider").ifBlank { inferProviderFromHost(host) }
        val base = PullRequestDetail(
            provider = provider,
            capabilities = baselineCaps,
            viewerPermissions = baselinePerms,
            projectId = pickString("projectId").ifBlank { ref.projectId },
            projectTitle = pickString("projectTitle"),
            workspaceRoot = pickString("workspaceRoot"),
            repository = pickString("repository").ifBlank { ref.repository },
            number = pickInt("number", ref.number),
            title = pickString("title"),
            body = metaObj.optString("body").takeUnless { metaObj.isNull("body") }.orEmpty(),
            url = pickString("url"),
            author = (summaryObj.optJSONObject("author") ?: metaObj.optJSONObject("author"))?.let(::parseActor),
            state = parseState(pickString("state")),
            isDraft = pickBoolean("isDraft", false),
            mergeability = parseMergeability(pickString("mergeability")),
            additions = pickInt("additions", 0),
            deletions = pickInt("deletions", 0),
            changedFiles = pickInt("changedFiles", 0),
            headBranch = pickString("headBranch"),
            baseBranch = pickString("baseBranch", "main"),
            createdAt = pickString("createdAt").ifBlank { pickString("updatedAt") },
            updatedAt = pickString("updatedAt"),
            mergedAt = pickString("mergedAt").ifBlank { null },
            closedAt = pickString("closedAt").ifBlank { null },
            reviewers = parseActors(metaObj.optJSONArray("reviewers") ?: summaryObj.optJSONArray("reviewers")),
            labels = parseLabels(summaryObj.optJSONArray("labels") ?: metaObj.optJSONArray("labels")),
            checks = parseChecks(metaObj.optJSONArray("checks") ?: summaryObj.optJSONArray("checks")),
            mergeMethodsAllowed = baselineCaps.mergeMethods.toSet(),
            headSha = metaObj.optString("headSha").takeUnless { metaObj.isNull("headSha") }?.ifBlank { null }
                ?: summaryObj.optString("headSha").takeUnless { summaryObj.isNull("headSha") }?.ifBlank { null },
            behindBy = if (metaObj.has("behindBy") && !metaObj.isNull("behindBy")) metaObj.optInt("behindBy") else null,
            baseComparison = parseBaseComparison(metaObj.optString("baseComparison")),
            maintainerCanModify = if (metaObj.has("maintainerCanModify") && !metaObj.isNull("maintainerCanModify")) {
                metaObj.optBoolean("maintainerCanModify")
            } else {
                null
            },
        )
        return if (metaObj.has("capabilities") || metaObj.has("viewerPermissions")) {
            applyCapabilitiesPayload(base, metaObj)
        } else {
            base
        }
    }

    private fun applyCapabilitiesPayload(detail: PullRequestDetail, payload: JSONObject): PullRequestDetail {
        val capsObj = payload.optJSONObject("capabilities")
        val permsObj = payload.optJSONObject("viewerPermissions")
        val nextCaps = if (capsObj != null) {
            val actions = parseActionList(capsObj.optJSONArray("actions"), detail.capabilities.actions)
            val mergeMethods = parseMergeMethodList(capsObj.optJSONArray("mergeMethods"), detail.capabilities.mergeMethods)
            val updateMethods = parseUpdateMethodList(capsObj.optJSONArray("updateMethods"))
            val reviewObj = capsObj.optJSONObject("review")
            val reviewCaps = if (reviewObj != null) {
                PullRequestReviewCapabilities(
                    inlineComment = reviewObj.optBoolean("inlineComment", true),
                    rangeComment = reviewObj.optBoolean("rangeComment", false),
                    reply = reviewObj.optBoolean("reply", true),
                    resolve = reviewObj.optBoolean("resolve", true),
                    verdicts = parseVerdictList(reviewObj.optJSONArray("verdicts"), PullRequestReviewVerdict.entries),
                )
            } else {
                detail.capabilities.review
            }
            val reviewersObj = capsObj.optJSONObject("reviewers")
            val reviewerCaps = if (reviewersObj != null) {
                PullRequestReviewerCapabilities(
                    request = reviewersObj.optBoolean("request", true),
                    listCandidates = reviewersObj.optBoolean("listCandidates", true),
                    searchCandidates = reviewersObj.optBoolean("searchCandidates", false),
                )
            } else {
                detail.capabilities.reviewers
            }
            val editObj = capsObj.optJSONObject("edit")
            val editCaps = if (editObj != null) {
                PullRequestEditCapabilities(
                    changeRequest = editObj.optBoolean("changeRequest", false),
                    comment = editObj.optBoolean("comment", false),
                    maintainerEdits = editObj.optBoolean("maintainerEdits", false),
                )
            } else {
                detail.capabilities.edit
            }
            val viewedFilesVal = capsObj.opt("viewedFiles")
            val viewedFilesSupported = when (viewedFilesVal) {
                is Boolean -> viewedFilesVal
                is String -> viewedFilesVal.equals("host", true) || viewedFilesVal.equals("true", true)
                else -> detail.capabilities.viewedFiles
            }
            PullRequestCapabilities(
                diff = capsObj.optBoolean("diff", detail.capabilities.diff),
                comment = capsObj.optBoolean("comment", detail.capabilities.comment),
                actions = actions,
                mergeMethods = mergeMethods,
                search = capsObj.optBoolean("search", detail.capabilities.search),
                review = reviewCaps,
                reviewers = reviewerCaps,
                deleteBranch = capsObj.optBoolean("deleteBranch", PullRequestAction.DELETE_BRANCH in actions),
                updateMethods = updateMethods,
                reactions = capsObj.optBoolean("reactions", detail.capabilities.reactions),
                viewedFiles = viewedFilesSupported,
                edit = editCaps,
                stacks = capsObj.optBoolean("stacks", detail.capabilities.stacks),
                labels = capsObj.optBoolean("labels", detail.capabilities.labels),
                mentions = capsObj.optBoolean("mentions", detail.capabilities.mentions),
            )
        } else {
            detail.capabilities
        }
        val nextPerms = if (permsObj != null) {
            PullRequestViewerPermissions(
                actions = parseActionList(permsObj.optJSONArray("actions"), emptyList()),
                comment = permsObj.optBoolean("comment", false),
                resolve = permsObj.optBoolean("resolve", false),
                verdicts = parseVerdictList(permsObj.optJSONArray("verdicts"), emptyList()),
                requestReviewers = permsObj.optBoolean("requestReviewers", false),
                updateMethods = if (permsObj.has("updateMethods") && !permsObj.isNull("updateMethods")) {
                    parseUpdateMethodList(permsObj.optJSONArray("updateMethods"))
                } else {
                    null
                },
                labels = if (permsObj.has("labels") && !permsObj.isNull("labels")) permsObj.optBoolean("labels") else null,
                editChangeRequest = if (permsObj.has("editChangeRequest") && !permsObj.isNull("editChangeRequest")) {
                    permsObj.optBoolean("editChangeRequest")
                } else {
                    null
                },
                maintainerEdits = if (permsObj.has("maintainerEdits") && !permsObj.isNull("maintainerEdits")) {
                    permsObj.optBoolean("maintainerEdits")
                } else {
                    null
                },
            )
        } else {
            detail.viewerPermissions
        }
        val autoMergeEnabled = if (payload.has("autoMergeEnabled") && !payload.isNull("autoMergeEnabled")) {
            payload.optBoolean("autoMergeEnabled")
        } else {
            detail.autoMergeEnabled
        }
        val autoMergeMethod = payload.optString("autoMergeMethod")
            .takeUnless { payload.isNull("autoMergeMethod") }
            ?.let(::parseMergeMethod)
            ?: detail.autoMergeMethod
        val workflowApprovals = if (payload.has("workflowApprovalsRequired") && !payload.isNull("workflowApprovalsRequired")) {
            payload.optInt("workflowApprovalsRequired")
        } else {
            detail.workflowApprovalsRequired
        }
        return detail.copy(
            capabilities = nextCaps,
            viewerPermissions = nextPerms,
            mergeMethodsAllowed = nextCaps.mergeMethods.toSet(),
            autoMergeEnabled = autoMergeEnabled,
            autoMergeMethod = autoMergeMethod,
            workflowApprovalsRequired = workflowApprovals,
        )
    }

    private fun parseReviewThreads(arr: JSONArray?, isOverview: Boolean): List<PullRequestReviewThread> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val t = arr.optJSONObject(i) ?: continue
                val tcArr = t.optJSONArray("comments") ?: JSONArray()
                val tComments = buildList(tcArr.length()) {
                    for (j in 0 until tcArr.length()) {
                        val tc = tcArr.optJSONObject(j) ?: continue
                        add(
                            PullRequestThreadComment(
                                id = tc.optString("id"),
                                author = tc.optJSONObject("author")?.let(::parseActor),
                                body = tc.optString("body"),
                                createdAt = tc.optString("createdAt"),
                                url = tc.optString("url").takeUnless { tc.isNull("url") }?.ifBlank { null },
                                editedAt = tc.optString("editedAt").takeUnless { tc.isNull("editedAt") }?.ifBlank { null },
                                reviewUrl = tc.optString("reviewUrl").takeUnless { tc.isNull("reviewUrl") }?.ifBlank { null },
                                reactions = parseReactions(tc.optJSONArray("reactions")),
                                canEdit = if (tc.has("canEdit") && !tc.isNull("canEdit")) tc.optBoolean("canEdit") else null,
                                diffHunk = tc.optString("diffHunk").takeUnless { tc.isNull("diffHunk") }?.ifBlank { null },
                                originalStartLine = if (tc.has("originalStartLine") && !tc.isNull("originalStartLine")) {
                                    tc.optInt("originalStartLine")
                                } else {
                                    null
                                },
                                originalLine = if (tc.has("originalLine") && !tc.isNull("originalLine")) {
                                    tc.optInt("originalLine")
                                } else {
                                    null
                                },
                            ),
                        )
                    }
                }
                add(
                    PullRequestReviewThread(
                        id = t.optString("id"),
                        path = if (isOverview || t.isNull("path")) null else t.optString("path").ifBlank { null },
                        line = if (isOverview || !t.has("line") || t.isNull("line")) null else t.optInt("line"),
                        side = if (t.optString("side").equals("left", true)) PullRequestDiffSide.LEFT else PullRequestDiffSide.RIGHT,
                        isResolved = t.optBoolean("isResolved", false),
                        isOutdated = t.optBoolean("isOutdated", false),
                        comments = tComments,
                        commentCount = if (t.has("commentCount") && !t.isNull("commentCount")) t.optInt("commentCount") else null,
                        nextCommentsCursor = t.optString("nextCommentsCursor").takeUnless { t.isNull("nextCommentsCursor") }?.ifBlank { null },
                        canResolve = if (t.has("canResolve") && !t.isNull("canResolve")) t.optBoolean("canResolve") else null,
                    ),
                )
            }
        }
    }

    private fun parseReactions(arr: JSONArray?): List<PullRequestReaction> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val r = arr.optJSONObject(i) ?: continue
                val content = PullRequestReactionContent.entries.firstOrNull {
                    it.wire.equals(r.optString("content"), true)
                } ?: continue
                val actorsArr = r.optJSONArray("actors") ?: JSONArray()
                val actors = buildList(actorsArr.length()) {
                    for (j in 0 until actorsArr.length()) {
                        val a = actorsArr.optString(j)
                        if (a.isNotBlank()) add(a)
                    }
                }
                add(
                    PullRequestReaction(
                        content = content,
                        count = r.optInt("count", actors.size),
                        actors = actors,
                        viewerHasReacted = r.optBoolean("viewerHasReacted", false),
                    ),
                )
            }
        }
    }

    private fun parseCommentKind(raw: String): PullRequestCommentKind =
        PullRequestCommentKind.entries.firstOrNull { it.wire.equals(raw, true) }
            ?: when (raw.trim().lowercase().replace('_', '-')) {
                "review-comment" -> PullRequestCommentKind.REVIEW_COMMENT
                "review" -> PullRequestCommentKind.REVIEW
                else -> PullRequestCommentKind.ISSUE_COMMENT
            }

    private fun parseActionList(arr: JSONArray?, fallback: List<PullRequestAction>): List<PullRequestAction> {
        if (arr == null) return fallback
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val wire = arr.optString(i).trim().lowercase().replace('_', '-')
                PullRequestAction.entries.firstOrNull { it.wire == wire }?.let(::add)
            }
        }
    }

    private fun parseMergeMethod(raw: String): PullRequestMergeMethod? {
        val normalized = raw.trim().lowercase().replace('_', '-')
        return PullRequestMergeMethod.entries.firstOrNull { it.wire == normalized }
    }

    private fun parseMergeMethodList(arr: JSONArray?, fallback: List<PullRequestMergeMethod>): List<PullRequestMergeMethod> {
        if (arr == null) return fallback
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                parseMergeMethod(arr.optString(i))?.let(::add)
            }
        }
    }

    private fun parseUpdateMethodList(arr: JSONArray?): List<PullRequestUpdateMethod> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val wire = arr.optString(i).trim().lowercase()
                PullRequestUpdateMethod.entries.firstOrNull { it.wire == wire }?.let(::add)
            }
        }
    }

    private fun parseVerdictList(arr: JSONArray?, fallback: List<PullRequestReviewVerdict>): List<PullRequestReviewVerdict> {
        if (arr == null) return fallback
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val wire = arr.optString(i).trim().lowercase().replace('_', '-')
                PullRequestReviewVerdict.entries.firstOrNull { it.wire == wire }?.let(::add)
            }
        }
    }

    private fun parseActor(obj: JSONObject) = PullRequestActor(
        login = obj.optString("login"),
        name = obj.optString("name").ifBlank { null },
        avatarUrl = obj.optString("avatarUrl").ifBlank { null },
        isBot = obj.optBoolean("isBot", false),
    )

    private fun parseActors(arr: JSONArray?): List<PullRequestActor> =
        if (arr == null) emptyList() else buildList(arr.length()) {
            for (i in 0 until arr.length()) arr.optJSONObject(i)?.let { add(parseActor(it)) }
        }

    private fun parseLabels(arr: JSONArray?): List<PullRequestLabel> =
        if (arr == null) emptyList() else buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val l = arr.optJSONObject(i) ?: continue
                add(PullRequestLabel(l.optString("name"), l.optString("color").ifBlank { null }, l.optString("description").ifBlank { null }))
            }
        }

    private fun parseCheckStatus(rawStatus: String, rawConclusion: String?): PullRequestCheckStatus {
        val normalizedStatus = rawStatus.trim().lowercase().replace('_', '-')
        PullRequestCheckStatus.entries.firstOrNull { it.wire == normalizedStatus }?.let { return it }
        val conclusion = rawConclusion?.trim()?.lowercase()?.replace('_', '-').orEmpty()
        if (normalizedStatus == "completed" || conclusion.isNotEmpty()) {
            return when (conclusion) {
                "success" -> PullRequestCheckStatus.SUCCESS
                "failure", "timed-out", "startup-failure", "error" -> PullRequestCheckStatus.FAILURE
                "action-required" -> PullRequestCheckStatus.ACTION_REQUIRED
                "skipped" -> PullRequestCheckStatus.SKIPPED
                "neutral", "stale" -> PullRequestCheckStatus.NEUTRAL
                "cancelled", "canceled" -> PullRequestCheckStatus.CANCELLED
                else -> PullRequestCheckStatus.PENDING
            }
        }
        return PullRequestCheckStatus.PENDING
    }

    private fun parseChecks(arr: JSONArray?): List<PullRequestCheck> =
        if (arr == null) emptyList() else buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val c = arr.optJSONObject(i) ?: continue
                val conclusion = c.optString("conclusion").takeUnless { c.isNull("conclusion") }?.ifBlank { null }
                val status = parseCheckStatus(c.optString("status"), conclusion)
                add(
                    PullRequestCheck(
                        name = c.optString("name"),
                        status = status,
                        description = c.optString("description").takeUnless { c.isNull("description") }?.ifBlank { null },
                        url = c.optString("url").takeUnless { c.isNull("url") }?.ifBlank { null },
                        required = c.optBoolean("required", false),
                    ),
                )
            }
        }

    private fun parseState(raw: String): PullRequestState =
        PullRequestState.entries.firstOrNull { it.wire.equals(raw, true) } ?: PullRequestState.OPEN

    private fun parseMergeability(raw: String): PullRequestMergeability =
        PullRequestMergeability.entries.firstOrNull { it.wire.equals(raw, true) } ?: PullRequestMergeability.UNKNOWN

    private fun parseReviewDecision(raw: String): PullRequestReviewDecision? {
        val normalized = raw.trim().lowercase().replace('_', '-')
        return PullRequestReviewDecision.entries.firstOrNull { it.wire == normalized }
    }

    private fun parseChecksState(raw: String): PullRequestChecksState? =
        PullRequestChecksState.entries.firstOrNull { it.wire.equals(raw, true) }

    private fun parseBaseComparison(raw: String): PullRequestBaseComparison? {
        val normalized = raw.trim().lowercase().replace('_', '-')
        return PullRequestBaseComparison.entries.firstOrNull { it.wire == normalized }
    }

    companion object {
        private const val REMOTE_THREAD_PREFIX = "goat2-remote:"
        private val PR_URL_REGEX =
            Regex("""^https://([^/]+)/(.+?)/(?:-/)?(?:pull|merge_requests)/(\d+)(?:[/?#].*)?$""", RegexOption.IGNORE_CASE)
    }
}
