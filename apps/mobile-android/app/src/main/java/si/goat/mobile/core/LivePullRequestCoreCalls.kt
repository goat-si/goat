package si.goat.mobile.core

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.pullrequests.data.PullRequestAction
import si.goat.mobile.features.pullrequests.data.PullRequestActionInput
import si.goat.mobile.features.pullrequests.data.PullRequestActivity
import si.goat.mobile.features.pullrequests.data.PullRequestActor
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
import si.goat.mobile.features.pullrequests.data.PullRequestLineCount
import si.goat.mobile.features.pullrequests.data.PullRequestLinkedThread
import si.goat.mobile.features.pullrequests.data.PullRequestListEntry
import si.goat.mobile.features.pullrequests.data.PullRequestListInput
import si.goat.mobile.features.pullrequests.data.PullRequestListResult
import si.goat.mobile.features.pullrequests.data.PullRequestMergeMethod
import si.goat.mobile.features.pullrequests.data.PullRequestMergeability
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
import si.goat.mobile.features.pullrequests.data.PullRequestViewerPermissions
import si.goat.mobile.features.pullrequests.data.ThreadPullRequestLink
import si.goat.mobile.features.pullrequests.data.ThreadPullRequestLinkSource
import si.goat.mobile.features.pullrequests.data.ThreadPullRequestSnapshot
import java.util.UUID

/**
 * Live 34-method [PullRequestCoreCalls] implementation over canonical GOAT 2 `pull_request_*` and
 * `*_thread_pull_request` host RPCs (`packages/contracts-rs/schema/ClientFrame.schema.json`).
 */
internal class LivePullRequestCoreCalls(
    private val runtime: LiveGoatCoreClientRuntime,
) : PullRequestCoreCalls {

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun refJson(ref: PullRequestRef): JSONObject = JSONObject().apply {
        put("host", ref.host?.takeIf { it.isNotBlank() } ?: "github.com")
        put("repository", ref.repository)
        put("number", ref.number)
    }

    private fun projectCwd(environmentId: String, projectId: String): String =
        runtime.frames.projectsForEnvironment(environmentId)
            .firstOrNull { it.id == projectId }
            ?.workspaceRoot
            ?.takeIf { it.isNotBlank() }
            ?: "."

    private suspend inline fun <T> rpc(
        environmentId: String,
        method: String,
        params: JSONObject,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> = when (val res = runtime.performCanonicalRpc(environmentId, method, params, freshCid())) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> CoreValueResult.Success(parse(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()))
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
                reviewGuidesEnabled = true,
            )
        }
        return CoreValueResult.Success(envs)
    }

    override suspend fun listPullRequests(
        environmentId: String,
        input: PullRequestListInput,
    ): CoreValueResult<PullRequestListResult> {
        val params = JSONObject().apply {
            put("cwd", input.projectId?.let { projectCwd(environmentId, it) } ?: ".")
            put("state", input.state.wire)
            put("involvement", input.involvement?.wire ?: "all")
            put("limit", (input.limit ?: 50).coerceIn(1, 50))
            input.host?.let { put("host", it) }
            input.query?.takeIf { it.isNotBlank() }?.let { put("query", it) }
            input.filters?.author?.let { put("author", it) }
            input.filters?.review?.let { put("review", it.wire) }
            input.filters?.checks?.let { put("checks", it.wire) }
            if (input.filters?.draft != null) put("draft", input.filters.draft.wire == "only")
        }
        return rpc(environmentId, "pull_request_list", params) { root ->
            val payload = root.optJSONObject("pullRequestList") ?: root
            val arr = payload.optJSONArray("items")
                ?: payload.optJSONArray("entries")
                ?: payload.optJSONArray("pullRequests")
                ?: JSONArray()
            val entries = buildList(arr.length()) {
                for (i in 0 until arr.length()) arr.optJSONObject(i)?.let { add(parseEntry(it, payload)) }
            }
            PullRequestListResult(
                viewers = emptyMap(),
                providers = emptyList(),
                entries = entries,
                errors = emptyList(),
                truncated = payload.optBoolean("truncated", false),
                nextCursors = emptyMap(),
            )
        }
    }

    override suspend fun loadPullRequestListStats(
        environmentId: String,
        refs: List<PullRequestRef>,
    ): CoreValueResult<List<PullRequestDiffStat>> = CoreValueResult.Success(
        refs.map { PullRequestDiffStat(it.projectId, it.repository, it.number, 0, 0, it.host) },
    )

    override suspend fun loadPullRequestFilterOptions(
        environmentId: String,
        input: PullRequestFilterOptionsInput,
    ): CoreValueResult<PullRequestFilterOptions> {
        val params = JSONObject().apply {
            put("cwd", input.projectId?.let { projectCwd(environmentId, it) } ?: ".")
            put("relation", "all")
            put("state", "all")
            put("limit", 50)
            input.query?.let { put("query", it) }
        }
        return rpc(environmentId, "pull_request_search", params) { root ->
            val payload = root.optJSONObject("pullRequestSearch") ?: root
            PullRequestFilterOptions(
                labels = parseLabels(payload.optJSONArray("labels")),
                authors = parseActors(payload.optJSONArray("authors")),
                truncated = payload.optBoolean("truncated", false),
            )
        }
    }

    override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
        val params = JSONObject().apply {
            put("cwd", projectCwd(ref.environmentId, ref.projectId))
            put("pullRequest", refJson(ref))
            put("includeDetail", true)
        }
        return rpc(ref.environmentId, "pull_request_get", params) { parseDetail(it, ref) }
    }

    override suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> {
        val params = JSONObject().apply {
            put("cwd", projectCwd(ref.environmentId, ref.projectId))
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
                            kind = PullRequestCommentKind.ISSUE_COMMENT,
                            author = c.optJSONObject("author")?.let(::parseActor),
                            body = c.optString("body"),
                            createdAt = c.optString("createdAt"),
                            url = c.optString("url").ifBlank { null },
                            path = c.optString("path").ifBlank { null },
                            reviewState = c.optString("reviewState").ifBlank { null },
                        ),
                    )
                }
            }
            val threadsArr = payload.optJSONArray("reviewThreads") ?: JSONArray()
            val threads = buildList(threadsArr.length()) {
                for (i in 0 until threadsArr.length()) {
                    val t = threadsArr.optJSONObject(i) ?: continue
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
                                    url = tc.optString("url").ifBlank { null },
                                ),
                            )
                        }
                    }
                    add(
                        PullRequestReviewThread(
                            id = t.optString("id"),
                            path = t.optString("path").ifBlank { null },
                            line = if (t.has("line") && !t.isNull("line")) t.optInt("line") else null,
                            side = if (t.optString("side").equals("left", true)) PullRequestDiffSide.LEFT else PullRequestDiffSide.RIGHT,
                            isResolved = t.optBoolean("isResolved", false),
                            isOutdated = t.optBoolean("isOutdated", false),
                            comments = tComments,
                        ),
                    )
                }
            }
            val commitsArr = payload.optJSONArray("commits") ?: JSONArray()
            val commits = buildList(commitsArr.length()) {
                for (i in 0 until commitsArr.length()) {
                    val cm = commitsArr.optJSONObject(i) ?: continue
                    add(
                        PullRequestCommit(
                            oid = cm.optString("oid").ifBlank { cm.optString("sha") },
                            messageHeadline = cm.optString("messageHeadline").ifBlank { cm.optString("message") },
                            committedDate = cm.optString("committedDate"),
                        ),
                    )
                }
            }
            PullRequestActivity(
                comments = comments,
                commentCount = payload.optInt("commentCount", comments.size),
                commentsTruncated = payload.optBoolean("commentsTruncated", false),
                reviewThreads = threads,
                commits = commits,
            )
        }
    }

    override suspend fun loadPullRequestChecks(ref: PullRequestRef): CoreValueResult<List<PullRequestCheck>> {
        val params = JSONObject().apply {
            put("cwd", projectCwd(ref.environmentId, ref.projectId))
            put("pullRequest", refJson(ref))
            put("includeWorkflows", true)
        }
        return rpc(ref.environmentId, "pull_request_workflow_runs", params) { root ->
            val payload = root.optJSONObject("pullRequestWorkflowRuns")
                ?: root.optJSONObject("pullRequestDetail")
                ?: root
            parseChecks(payload.optJSONArray("checks") ?: payload.optJSONArray("runs"))
        }
    }

    override suspend fun loadPullRequestStack(ref: PullRequestRef): CoreValueResult<PullRequestStack?> {
        val params = JSONObject().apply {
            put("cwd", projectCwd(ref.environmentId, ref.projectId))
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
            CoreValueResult.Success(PullRequestThreadCommentsResult(found?.comments.orEmpty(), nextCursor = null))
        }
    }

    override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> {
        val params = JSONObject().apply {
            put("cwd", projectCwd(input.ref.environmentId, input.ref.projectId))
            put("pullRequest", refJson(input.ref))
            input.cursor?.let { put("cursor", it) }
            input.commit?.let { put("commit", it) }
            input.path?.let { put("path", it) }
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
        val params = JSONObject().apply {
            put("cwd", projectCwd(ref.environmentId, ref.projectId))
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
        for (change in files) {
            val params = JSONObject().apply {
                put("cwd", projectCwd(ref.environmentId, ref.projectId))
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
        val params = JSONObject().apply {
            put("cwd", projectCwd(input.ref.environmentId, input.ref.projectId))
            put("pullRequest", refJson(input.ref))
            put(
                "input",
                JSONObject().apply {
                    put("action", input.action.wire)
                    input.headSha?.let { put("headSha", it) }
                    input.mergeMethod?.let { put("mergeMethod", it.wire) }
                    input.updateMethod?.let { put("updateMethod", it.wire) }
                },
            )
        }
        return unitRpc(input.ref.environmentId, "pull_request_run_action", params)
    }

    override suspend fun updatePullRequest(input: PullRequestUpdateInput): CoreValueResult<Unit> {
        val params = JSONObject().apply {
            put("cwd", projectCwd(input.ref.environmentId, input.ref.projectId))
            put("pullRequest", refJson(input.ref))
            put(
                "input",
                JSONObject().apply {
                    input.title?.let { put("title", it) }
                    input.body?.let { put("body", it) }
                    input.maintainerCanModify?.let { put("maintainerCanModify", it) }
                },
            )
        }
        return unitRpc(input.ref.environmentId, "pull_request_update", params)
    }

    override suspend fun commentOnPullRequest(ref: PullRequestRef, body: String): CoreValueResult<Unit> =
        unitRpc(
            ref.environmentId,
            "pull_request_comment",
            JSONObject()
                .put("cwd", projectCwd(ref.environmentId, ref.projectId))
                .put("pullRequest", refJson(ref))
                .put("input", JSONObject().put("body", body)),
        )

    override suspend fun updatePullRequestComment(
        ref: PullRequestRef,
        commentId: String,
        kind: PullRequestEditableCommentKind,
        body: String,
    ): CoreValueResult<Unit> = unitRpc(
        ref.environmentId,
        "pull_request_update_comment",
        JSONObject()
            .put("cwd", projectCwd(ref.environmentId, ref.projectId))
            .put("pullRequest", refJson(ref))
            .put("input", JSONObject().put("commentId", commentId).put("kind", kind.wire).put("body", body)),
    )

    override suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput): CoreValueResult<Unit> {
        val commentsArr = JSONArray()
        for (draft in input.comments) {
            commentsArr.put(
                JSONObject().apply {
                    put("path", draft.path)
                    put("body", draft.body)
                    draft.oldPath?.let { put("oldPath", it) }
                    val positionObj = when (val pos = draft.position) {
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
                    put("position", positionObj)
                },
            )
        }
        val params = JSONObject()
            .put("cwd", projectCwd(input.ref.environmentId, input.ref.projectId))
            .put("pullRequest", refJson(input.ref))
            .put(
                "input",
                JSONObject().apply {
                    put("verdict", input.verdict.wire)
                    put("body", input.body)
                    put("comments", commentsArr)
                    input.expectedHeadSha?.let { put("expectedHeadSha", it) }
                },
            )
        return unitRpc(input.ref.environmentId, "pull_request_submit_review", params)
    }

    override suspend fun replyToPullRequestThread(ref: PullRequestRef, threadId: String, body: String): CoreValueResult<Unit> =
        unitRpc(
            ref.environmentId,
            "pull_request_reply_thread",
            JSONObject()
                .put("cwd", projectCwd(ref.environmentId, ref.projectId))
                .put("pullRequest", refJson(ref))
                .put("input", JSONObject().put("threadId", threadId).put("body", body)),
        )

    override suspend fun setPullRequestThreadResolution(
        ref: PullRequestRef,
        threadId: String,
        resolved: Boolean,
    ): CoreValueResult<Unit> = unitRpc(
        ref.environmentId,
        "pull_request_set_thread_resolution",
        JSONObject()
            .put("cwd", projectCwd(ref.environmentId, ref.projectId))
            .put("pullRequest", refJson(ref))
            .put("input", JSONObject().put("threadId", threadId).put("resolved", resolved)),
    )

    override suspend fun setPullRequestReaction(input: PullRequestReactionInput): CoreValueResult<Unit> = unitRpc(
        input.ref.environmentId,
        "pull_request_set_reaction",
        JSONObject()
            .put("cwd", projectCwd(input.ref.environmentId, input.ref.projectId))
            .put("pullRequest", refJson(input.ref))
            .put(
                "input",
                JSONObject().apply {
                    put("content", input.content.wire)
                    put("reacted", input.reacted)
                    input.subjectId?.let { put("subjectId", it) }
                },
            ),
    )

    override suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?): CoreValueResult<Unit> {
        val params = JSONObject().apply {
            put("cwd", ref?.let { projectCwd(environmentId, it.projectId) } ?: ".")
            if (ref != null) {
                put("pullRequest", refJson(ref))
                put("refresh", true)
            } else {
                put("state", "all")
                put("involvement", "all")
                put("limit", 1)
                put("refresh", true)
            }
        }
        return unitRpc(environmentId, if (ref != null) "pull_request_get" else "pull_request_list", params)
    }

    override suspend fun loadPullRequestReviewerCandidates(
        ref: PullRequestRef,
        query: String?,
    ): CoreValueResult<PullRequestReviewerCandidateList> {
        val params = JSONObject()
            .put("cwd", projectCwd(ref.environmentId, ref.projectId))
            .put("pullRequest", refJson(ref))
            .put("input", JSONObject().apply { query?.let { put("query", it) } })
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
        val arr = JSONArray()
        reviewers.forEach { r -> arr.put(JSONObject().put("id", r.id).put("kind", r.kind.wire)) }
        return unitRpc(
            ref.environmentId,
            "pull_request_request_reviewers",
            JSONObject()
                .put("cwd", projectCwd(ref.environmentId, ref.projectId))
                .put("pullRequest", refJson(ref))
                .put("input", JSONObject().put("reviewers", arr).put("requested", requested)),
        )
    }

    override suspend fun loadPullRequestLabelCandidates(ref: PullRequestRef): CoreValueResult<PullRequestLabelCandidateList> {
        val params = JSONObject()
            .put("cwd", projectCwd(ref.environmentId, ref.projectId))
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

    override suspend fun setPullRequestLabels(ref: PullRequestRef, labels: List<String>, applied: Boolean): CoreValueResult<Unit> =
        unitRpc(
            ref.environmentId,
            "pull_request_set_labels",
            JSONObject()
                .put("cwd", projectCwd(ref.environmentId, ref.projectId))
                .put("pullRequest", refJson(ref))
                .put("input", JSONObject().put("labels", JSONArray(labels)).put("applied", applied)),
        )

    override suspend fun loadPullRequestLinkedThreads(ref: PullRequestRef): CoreValueResult<List<PullRequestLinkedThread>> {
        val params = JSONObject()
            .put("cwd", projectCwd(ref.environmentId, ref.projectId))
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

    override suspend fun loadThreadPullRequests(environmentId: String, threadId: String): CoreValueResult<List<ThreadPullRequestLink>> {
        val rawTid = HostScopedThreadId.parse(threadId, environmentId).threadId
        val params = JSONObject().put("threadId", rawTid)
        return rpc(environmentId, "thread_pull_request", params) { root ->
            val payload = root.optJSONObject("threadPullRequest") ?: root
            val arr = payload.optJSONArray("pullRequests")
                ?: payload.optJSONArray("links")
                ?: payload.optJSONObject("pullRequest")?.let { JSONArray().put(it) }
                ?: JSONArray()
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val l = arr.optJSONObject(i) ?: continue
                    val snapObj = l.optJSONObject("snapshot")
                    val snapshot = snapObj?.let {
                        ThreadPullRequestSnapshot(
                            title = it.optString("title"),
                            state = parseState(it.optString("state")),
                            isDraft = it.optBoolean("isDraft", false),
                            additions = it.optInt("additions", 0),
                            deletions = it.optInt("deletions", 0),
                        )
                    }
                    add(
                        ThreadPullRequestLink(
                            url = l.optString("url"),
                            provider = l.optString("provider", "github"),
                            repository = l.optString("repository"),
                            number = l.optInt("number"),
                            projectId = l.optString("projectId").ifBlank { null },
                            source = ThreadPullRequestLinkSource.MANUAL,
                            watching = l.optBoolean("watching", false),
                            snapshot = snapshot,
                        ),
                    )
                }
            }
        }
    }

    override suspend fun linkThreadPullRequest(environmentId: String, threadId: String, input: String): CoreValueResult<Unit> {
        val rawTid = HostScopedThreadId.parse(threadId, environmentId).threadId
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("url", input)
            .put("pullRequest", parsePrRefFromInput(input))
        return unitRpc(environmentId, "link_thread_pull_request", params)
    }

    override suspend fun unlinkThreadPullRequest(environmentId: String, threadId: String, url: String): CoreValueResult<Unit> {
        val rawTid = HostScopedThreadId.parse(threadId, environmentId).threadId
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("pullRequest", parsePrRefFromInput(url))
        return unitRpc(environmentId, "unlink_thread_pull_request", params)
    }

    override suspend fun setThreadPullRequestWatch(
        environmentId: String,
        threadId: String,
        url: String,
        watching: Boolean,
    ): CoreValueResult<Unit> {
        val rawTid = HostScopedThreadId.parse(threadId, environmentId).threadId
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("url", url)
            .put("pullRequest", parsePrRefFromInput(url))
            .put("watching", watching)
        return unitRpc(environmentId, "watch_thread_pull_request", params)
    }

    private fun parsePrRefFromInput(input: String): JSONObject {
        val trimmed = input.trim()
        val urlMatch = Regex("https?://([^/]+)/([^/]+/[^/]+)/pull/(\\d+)").find(trimmed)
        if (urlMatch != null) {
            return JSONObject()
                .put("host", urlMatch.groupValues[1])
                .put("repository", urlMatch.groupValues[2])
                .put("number", urlMatch.groupValues[3].toIntOrNull() ?: 1)
        }
        val num = trimmed.removePrefix("#").toIntOrNull() ?: 1
        return JSONObject().put("host", "github.com").put("repository", "").put("number", num)
    }

    private fun parseEntry(obj: JSONObject, parent: JSONObject? = null): PullRequestListEntry = PullRequestListEntry(
        provider = obj.optString("provider", "github"),
        host = obj.optString("host").ifBlank { parent?.optString("host").orEmpty().ifBlank { "github.com" } },
        projectId = obj.optString("projectId"),
        projectTitle = obj.optString("projectTitle"),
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
        createdAt = obj.optString("createdAt"),
        updatedAt = obj.optString("updatedAt"),
        viewerReviewRequested = obj.optBoolean("viewerReviewRequested", false),
        labels = parseLabels(obj.optJSONArray("labels")),
        reviewDecision = parseReviewDecision(obj.optString("reviewDecision")),
        checksState = parseChecksState(obj.optString("checksState")),
    )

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
        val defaultCaps = PullRequestCapabilities(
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
        val defaultPerms = PullRequestViewerPermissions(
            actions = defaultCaps.actions,
            comment = true,
            resolve = true,
            verdicts = PullRequestReviewVerdict.entries,
            requestReviewers = true,
            labels = true,
            editChangeRequest = true,
        )
        return PullRequestDetail(
            provider = pickString("provider", "github"),
            capabilities = defaultCaps,
            viewerPermissions = defaultPerms,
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
            createdAt = pickString("createdAt"),
            updatedAt = pickString("updatedAt"),
            mergedAt = pickString("mergedAt").ifBlank { null },
            closedAt = pickString("closedAt").ifBlank { null },
            reviewers = parseActors(metaObj.optJSONArray("reviewers") ?: summaryObj.optJSONArray("reviewers")),
            labels = parseLabels(summaryObj.optJSONArray("labels") ?: metaObj.optJSONArray("labels")),
            checks = parseChecks(metaObj.optJSONArray("checks") ?: summaryObj.optJSONArray("checks")),
            mergeMethodsAllowed = setOf(PullRequestMergeMethod.SQUASH, PullRequestMergeMethod.MERGE, PullRequestMergeMethod.REBASE),
            headSha = metaObj.optString("headSha").takeUnless { metaObj.isNull("headSha") }?.ifBlank { null }
                ?: summaryObj.optString("headSha").takeUnless { summaryObj.isNull("headSha") }?.ifBlank { null },
        )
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

    private fun parseChecks(arr: JSONArray?): List<PullRequestCheck> =
        if (arr == null) emptyList() else buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val c = arr.optJSONObject(i) ?: continue
                val status = PullRequestCheckStatus.entries.firstOrNull { it.wire.equals(c.optString("status"), true) }
                    ?: PullRequestCheckStatus.PENDING
                add(
                    PullRequestCheck(
                        name = c.optString("name"),
                        status = status,
                        description = c.optString("description").ifBlank { null },
                        url = c.optString("url").ifBlank { null },
                        required = c.optBoolean("required", false),
                    ),
                )
            }
        }

    private fun parseState(raw: String): PullRequestState =
        PullRequestState.entries.firstOrNull { it.wire.equals(raw, true) } ?: PullRequestState.OPEN

    private fun parseMergeability(raw: String): PullRequestMergeability =
        PullRequestMergeability.entries.firstOrNull { it.wire.equals(raw, true) } ?: PullRequestMergeability.UNKNOWN

    private fun parseReviewDecision(raw: String): PullRequestReviewDecision? =
        PullRequestReviewDecision.entries.firstOrNull { it.wire.equals(raw, true) }

    private fun parseChecksState(raw: String): PullRequestChecksState? =
        PullRequestChecksState.entries.firstOrNull { it.wire.equals(raw, true) }
}
