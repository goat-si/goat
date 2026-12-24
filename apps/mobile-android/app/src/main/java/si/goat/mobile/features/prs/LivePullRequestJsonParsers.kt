package si.goat.mobile.features.prs

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestBaseComparison
import si.goat.mobile.features.prs.data.PullRequestCapabilities
import si.goat.mobile.features.prs.data.PullRequestCheck
import si.goat.mobile.features.prs.data.PullRequestCheckStatus
import si.goat.mobile.features.prs.data.PullRequestChecksState
import si.goat.mobile.features.prs.data.PullRequestComment
import si.goat.mobile.features.prs.data.PullRequestCommentKind
import si.goat.mobile.features.prs.data.PullRequestCommit
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestEditCapabilities
import si.goat.mobile.features.prs.data.PullRequestLabel
import si.goat.mobile.features.prs.data.PullRequestListEntry
import si.goat.mobile.features.prs.data.PullRequestMergeMethod
import si.goat.mobile.features.prs.data.PullRequestMergeability
import si.goat.mobile.features.prs.data.PullRequestReaction
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewCapabilities
import si.goat.mobile.features.prs.data.PullRequestReviewDecision
import si.goat.mobile.features.prs.data.PullRequestReviewThread
import si.goat.mobile.features.prs.data.PullRequestReviewVerdict
import si.goat.mobile.features.prs.data.PullRequestReviewerCapabilities
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestThreadComment
import si.goat.mobile.features.prs.data.PullRequestUpdateMethod
import si.goat.mobile.features.prs.data.PullRequestViewerPermissions

internal fun JSONObject.optStrOrNull(key: String): String? =
    if (isNull(key)) null else optString(key).ifBlank { null }

internal fun JSONObject.optIntOrNull(key: String): Int? =
    if (has(key) && !isNull(key)) optInt(key) else null

internal fun JSONObject.optBoolOrNull(key: String): Boolean? =
    if (has(key) && !isNull(key)) optBoolean(key) else null

internal inline fun <T> JSONArray?.mapObjects(transform: (JSONObject) -> T?): List<T> {
    if (this == null) return emptyList()
    return buildList(length()) {
        for (i in 0 until length()) optJSONObject(i)?.let(transform)?.let(::add)
    }
}

internal object LivePullRequestJsonParsers {

    fun inferProviderFromHost(host: String?): String {
        val normalized = host?.trim()?.lowercase().orEmpty()
        return when {
            "gitlab" in normalized -> "gitlab"
            "bitbucket" in normalized -> "bitbucket"
            "forgejo" in normalized || "gitea" in normalized -> "forgejo"
            else -> "github"
        }
    }

    fun parseEntry(
        obj: JSONObject,
        parent: JSONObject? = null,
        defaultProjectId: String = "",
        defaultProjectTitle: String = "",
    ): PullRequestListEntry {
        val host = obj.optString("host").ifBlank { parent?.optString("host").orEmpty().ifBlank { "github.com" } }
        return PullRequestListEntry(
            provider = obj.optString("provider").ifBlank { inferProviderFromHost(host) },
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

    fun parseDetail(root: JSONObject, ref: PullRequestRef): PullRequestDetail {
        val detailObj = root.optJSONObject("pullRequestDetail")
        val summaryObj = detailObj?.optJSONObject("summary")
            ?: root.optJSONObject("pullRequest")
            ?: root.optJSONObject("detail")
            ?: detailObj
            ?: root
        val metaObj = detailObj ?: summaryObj
        fun pickString(key: String, default: String = ""): String =
            summaryObj.optStrOrNull(key) ?: metaObj.optStrOrNull(key) ?: default
        fun pickInt(key: String, default: Int = 0): Int =
            summaryObj.optIntOrNull(key) ?: metaObj.optIntOrNull(key) ?: default
        fun pickBool(key: String, default: Boolean = false): Boolean =
            summaryObj.optBoolOrNull(key) ?: metaObj.optBoolOrNull(key) ?: default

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
        val base = PullRequestDetail(
            provider = pickString("provider").ifBlank { inferProviderFromHost(host) },
            capabilities = baselineCaps,
            viewerPermissions = baselinePerms,
            projectId = pickString("projectId").ifBlank { ref.projectId },
            projectTitle = pickString("projectTitle"),
            workspaceRoot = pickString("workspaceRoot"),
            repository = pickString("repository").ifBlank { ref.repository },
            number = pickInt("number", ref.number),
            title = pickString("title"),
            body = if (metaObj.isNull("body")) "" else metaObj.optString("body"),
            url = pickString("url"),
            author = (summaryObj.optJSONObject("author") ?: metaObj.optJSONObject("author"))?.let(::parseActor),
            state = parseState(pickString("state")),
            isDraft = pickBool("isDraft", false),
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
            headSha = metaObj.optStrOrNull("headSha") ?: summaryObj.optStrOrNull("headSha"),
            behindBy = metaObj.optIntOrNull("behindBy"),
            baseComparison = parseBaseComparison(metaObj.optString("baseComparison")),
            maintainerCanModify = metaObj.optBoolOrNull("maintainerCanModify"),
            mergeQueue = LivePullRequestWorkflowParsers.mergeQueue(metaObj.optJSONObject("mergeQueue")),
        )
        return if (metaObj.has("capabilities") || metaObj.has("viewerPermissions")) applyCapabilitiesPayload(base, metaObj) else base
    }

    fun applyCapabilitiesPayload(detail: PullRequestDetail, payload: JSONObject): PullRequestDetail {
        val nextCaps = payload.optJSONObject("capabilities")?.let { caps ->
            val actions = parseActionList(caps.optJSONArray("actions"), detail.capabilities.actions)
            val mergeMethods = parseMergeMethodList(caps.optJSONArray("mergeMethods"), detail.capabilities.mergeMethods)
            val reviewCaps = caps.optJSONObject("review")?.let { r ->
                PullRequestReviewCapabilities(
                    inlineComment = r.optBoolean("inlineComment", true),
                    rangeComment = r.optBoolean("rangeComment", false),
                    reply = r.optBoolean("reply", true),
                    resolve = r.optBoolean("resolve", true),
                    verdicts = parseVerdictList(r.optJSONArray("verdicts"), PullRequestReviewVerdict.entries),
                )
            } ?: detail.capabilities.review
            val reviewerCaps = caps.optJSONObject("reviewers")?.let { r ->
                PullRequestReviewerCapabilities(
                    request = r.optBoolean("request", true),
                    listCandidates = r.optBoolean("listCandidates", true),
                    searchCandidates = r.optBoolean("searchCandidates", false),
                )
            } ?: detail.capabilities.reviewers
            val editCaps = caps.optJSONObject("edit")?.let { e ->
                PullRequestEditCapabilities(
                    changeRequest = e.optBoolean("changeRequest", false),
                    comment = e.optBoolean("comment", false),
                    maintainerEdits = e.optBoolean("maintainerEdits", false),
                )
            } ?: detail.capabilities.edit
            val viewedFilesSupported = when (val v = caps.opt("viewedFiles")) {
                is Boolean -> v
                is String -> v.equals("host", true) || v.equals("true", true)
                else -> detail.capabilities.viewedFiles
            }
            PullRequestCapabilities(
                diff = caps.optBoolean("diff", detail.capabilities.diff),
                comment = caps.optBoolean("comment", detail.capabilities.comment),
                actions = actions,
                mergeMethods = mergeMethods,
                search = caps.optBoolean("search", detail.capabilities.search),
                review = reviewCaps,
                reviewers = reviewerCaps,
                deleteBranch = caps.optBoolean("deleteBranch", PullRequestAction.DELETE_BRANCH in actions),
                updateMethods = parseUpdateMethodList(caps.optJSONArray("updateMethods")),
                reactions = caps.optBoolean("reactions", detail.capabilities.reactions),
                viewedFiles = viewedFilesSupported,
                edit = editCaps,
                stacks = caps.optBoolean("stacks", detail.capabilities.stacks),
                labels = caps.optBoolean("labels", detail.capabilities.labels),
                mentions = caps.optBoolean("mentions", detail.capabilities.mentions),
                workflowRuns = caps.optBoolean("workflowRuns", false),
                forgeActions = LivePullRequestWorkflowParsers.actionKinds(caps),
                expectedHeadMergeMethods = parseMergeMethodList(caps.optJSONArray("expectedHeadMergeMethods"), emptyList()),
            )
        } ?: detail.capabilities
        val nextPerms = payload.optJSONObject("viewerPermissions")?.let { p ->
            PullRequestViewerPermissions(
                actions = parseActionList(p.optJSONArray("actions"), emptyList()),
                comment = p.optBoolean("comment", false),
                resolve = p.optBoolean("resolve", false),
                verdicts = parseVerdictList(p.optJSONArray("verdicts"), emptyList()),
                requestReviewers = p.optBoolean("requestReviewers", false),
                updateMethods = if (p.has("updateMethods") && !p.isNull("updateMethods")) {
                    parseUpdateMethodList(p.optJSONArray("updateMethods"))
                } else {
                    null
                },
                labels = p.optBoolOrNull("labels"),
                editChangeRequest = p.optBoolOrNull("editChangeRequest"),
                maintainerEdits = p.optBoolOrNull("maintainerEdits"),
                forgeActions = LivePullRequestWorkflowParsers.actionKinds(p),
            )
        } ?: detail.viewerPermissions
        return detail.copy(
            capabilities = nextCaps,
            viewerPermissions = nextPerms,
            mergeMethodsAllowed = nextCaps.mergeMethods.toSet(),
            autoMergeEnabled = payload.optBoolOrNull("autoMergeEnabled") ?: detail.autoMergeEnabled,
            autoMergeMethod = payload.optStrOrNull("autoMergeMethod")?.let(::parseMergeMethod) ?: detail.autoMergeMethod,
            workflowApprovalsRequired = payload.optIntOrNull("workflowApprovalsRequired") ?: detail.workflowApprovalsRequired,
        )
    }

    fun parseActivity(root: JSONObject): PullRequestActivity {
        val payload = root.optJSONObject("pullRequestTimeline") ?: root
        val comments = payload.optJSONArray("comments").mapObjects { c ->
            PullRequestComment(
                id = c.optString("id"),
                kind = parseCommentKind(c.optString("kind")),
                author = c.optJSONObject("author")?.let(::parseActor),
                body = c.optString("body"),
                createdAt = c.optString("createdAt"),
                url = c.optStrOrNull("url"),
                path = c.optStrOrNull("path"),
                reviewState = c.optStrOrNull("reviewState"),
                editedAt = c.optStrOrNull("editedAt"),
                reactions = parseReactions(c.optJSONArray("reactions")),
                canEdit = c.optBoolOrNull("canEdit"),
            )
        }
        val commits = payload.optJSONArray("commits").mapObjects { cm ->
            PullRequestCommit(
                oid = cm.optString("oid").ifBlank { cm.optString("sha") },
                messageHeadline = cm.optString("messageHeadline").ifBlank { cm.optString("message") },
                committedDate = cm.optString("committedDate"),
                additions = cm.optIntOrNull("additions"),
                deletions = cm.optIntOrNull("deletions"),
                authors = parseActors(cm.optJSONArray("authors")),
            )
        }
        return PullRequestActivity(
            comments = comments,
            commentCount = payload.optInt("commentCount", comments.size),
            commentsTruncated = payload.optBoolean("commentsTruncated", false),
            reviewThreads = parseReviewThreads(payload.optJSONArray("reviewThreads"), isOverview = false),
            commits = commits,
            overviewThreads = parseReviewThreads(payload.optJSONArray("overviewThreads"), isOverview = true),
            reviewThreadsTruncated = payload.optBoolean("reviewThreadsTruncated", false),
            reactions = parseReactions(payload.optJSONArray("reactions")),
            author = payload.optJSONObject("author")?.let(::parseActor),
            reviewers = if (payload.has("reviewers") && !payload.isNull("reviewers")) parseActors(payload.optJSONArray("reviewers")) else null,
        )
    }

    fun parseReviewThreads(arr: JSONArray?, isOverview: Boolean): List<PullRequestReviewThread> =
        arr.mapObjects { t ->
            val tComments = t.optJSONArray("comments").mapObjects { tc ->
                PullRequestThreadComment(
                    id = tc.optString("id"),
                    author = tc.optJSONObject("author")?.let(::parseActor),
                    body = tc.optString("body"),
                    createdAt = tc.optString("createdAt"),
                    url = tc.optStrOrNull("url"),
                    editedAt = tc.optStrOrNull("editedAt"),
                    reviewUrl = tc.optStrOrNull("reviewUrl"),
                    reactions = parseReactions(tc.optJSONArray("reactions")),
                    canEdit = tc.optBoolOrNull("canEdit"),
                    diffHunk = tc.optStrOrNull("diffHunk"),
                    originalStartLine = tc.optIntOrNull("originalStartLine"),
                    originalLine = tc.optIntOrNull("originalLine"),
                )
            }
            PullRequestReviewThread(
                id = t.optString("id"),
                path = if (isOverview) null else t.optStrOrNull("path"),
                line = if (isOverview) null else t.optIntOrNull("line"),
                side = if (t.optString("side").equals("left", true)) PullRequestDiffSide.LEFT else PullRequestDiffSide.RIGHT,
                isResolved = t.optBoolean("isResolved", false),
                isOutdated = t.optBoolean("isOutdated", false),
                comments = tComments,
                commentCount = t.optIntOrNull("commentCount"),
                nextCommentsCursor = t.optStrOrNull("nextCommentsCursor"),
                canResolve = t.optBoolOrNull("canResolve"),
            )
        }

    fun parseReactions(arr: JSONArray?): List<PullRequestReaction> = arr.mapObjects { r ->
        val content = PullRequestReactionContent.entries.firstOrNull { it.wire.equals(r.optString("content"), true) } ?: return@mapObjects null
        val actorsArr = r.optJSONArray("actors") ?: JSONArray()
        val actors = buildList(actorsArr.length()) {
            for (j in 0 until actorsArr.length()) actorsArr.optString(j).takeIf { it.isNotBlank() }?.let(::add)
        }
        PullRequestReaction(content, r.optInt("count", actors.size), actors, r.optBoolean("viewerHasReacted", false))
    }

    fun parseActor(obj: JSONObject) = PullRequestActor(
        login = obj.optString("login"),
        name = obj.optString("name").ifBlank { null },
        avatarUrl = obj.optString("avatarUrl").ifBlank { null },
        isBot = obj.optBoolean("isBot", false),
    )

    fun parseActors(arr: JSONArray?): List<PullRequestActor> = arr.mapObjects(::parseActor)

    fun parseLabels(arr: JSONArray?): List<PullRequestLabel> = arr.mapObjects { l ->
        PullRequestLabel(l.optString("name"), l.optString("color").ifBlank { null }, l.optString("description").ifBlank { null })
    }

    fun parseChecks(arr: JSONArray?): List<PullRequestCheck> = arr.mapObjects { c ->
        PullRequestCheck(
            name = c.optString("name"),
            status = parseCheckStatus(c.optString("status"), c.optStrOrNull("conclusion")),
            description = c.optStrOrNull("description"),
            url = c.optStrOrNull("url"),
            required = c.optBoolean("required", false),
        )
    }

    fun parseState(raw: String): PullRequestState =
        PullRequestState.entries.firstOrNull { it.wire.equals(raw, true) } ?: PullRequestState.OPEN

    fun parseMergeability(raw: String): PullRequestMergeability =
        PullRequestMergeability.entries.firstOrNull { it.wire.equals(raw, true) } ?: PullRequestMergeability.UNKNOWN

    fun parseReviewDecision(raw: String): PullRequestReviewDecision? =
        PullRequestReviewDecision.entries.firstOrNull { it.wire == raw.trim().lowercase().replace('_', '-') }

    fun parseChecksState(raw: String): PullRequestChecksState? =
        PullRequestChecksState.entries.firstOrNull { it.wire.equals(raw, true) }

    fun parseBaseComparison(raw: String): PullRequestBaseComparison? =
        PullRequestBaseComparison.entries.firstOrNull { it.wire == raw.trim().lowercase().replace('_', '-') }

    private fun parseCommentKind(raw: String): PullRequestCommentKind =
        PullRequestCommentKind.entries.firstOrNull { it.wire.equals(raw, true) }
            ?: when (raw.trim().lowercase().replace('_', '-')) {
                "review-comment" -> PullRequestCommentKind.REVIEW_COMMENT
                "review" -> PullRequestCommentKind.REVIEW
                else -> PullRequestCommentKind.ISSUE_COMMENT
            }

    private fun parseCheckStatus(rawStatus: String, rawConclusion: String?): PullRequestCheckStatus {
        val status = rawStatus.trim().lowercase().replace('_', '-')
        PullRequestCheckStatus.entries.firstOrNull { it.wire == status }?.let { return it }
        val conclusion = rawConclusion?.trim()?.lowercase()?.replace('_', '-').orEmpty()
        if (status == "completed" || conclusion.isNotEmpty()) {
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

    private fun parseActionList(arr: JSONArray?, fallback: List<PullRequestAction>): List<PullRequestAction> =
        if (arr == null) fallback else buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val w = arr.optString(i).trim().lowercase().replace('_', '-')
                PullRequestAction.entries.firstOrNull { it.wire == w }?.let(::add)
            }
        }

    private fun parseMergeMethod(raw: String): PullRequestMergeMethod? =
        PullRequestMergeMethod.entries.firstOrNull { it.wire == raw.trim().lowercase().replace('_', '-') }

    private fun parseMergeMethodList(arr: JSONArray?, fallback: List<PullRequestMergeMethod>): List<PullRequestMergeMethod> =
        if (arr == null) fallback else buildList(arr.length()) {
            for (i in 0 until arr.length()) parseMergeMethod(arr.optString(i))?.let(::add)
        }

    private fun parseUpdateMethodList(arr: JSONArray?): List<PullRequestUpdateMethod> =
        if (arr == null) emptyList() else buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                PullRequestUpdateMethod.entries.firstOrNull { it.wire == arr.optString(i).trim().lowercase() }?.let(::add)
            }
        }

    private fun parseVerdictList(arr: JSONArray?, fallback: List<PullRequestReviewVerdict>): List<PullRequestReviewVerdict> =
        if (arr == null) fallback else buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val w = arr.optString(i).trim().lowercase().replace('_', '-')
                PullRequestReviewVerdict.entries.firstOrNull { it.wire == w }?.let(::add)
            }
        }
}
