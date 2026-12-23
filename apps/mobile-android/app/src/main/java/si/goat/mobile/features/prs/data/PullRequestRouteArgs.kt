package si.goat.mobile.features.prs.data

import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams

/**
 * Typed params for the pull request child routes, carried in [GoatRouteParams] (lane A1's bag for params RN passes in
 * memory). Shapes follow RN: PullRequestParams (usePullRequestDiff.ts:26-38), PullRequestFileRouteProps
 * (PullRequestRouteScreen.tsx:791-798), InlineCommentParams (PullRequestInlineCommentScreen.tsx:22-29),
 * PullRequestEditParams (PullRequestEditScreen.tsx:19-29), PullRequestFilterSearchParams
 * (PullRequestFilterSearchScreen.tsx:30-40) and GuideStopParams (guide/PullRequestGuideScreen.tsx:38-42).
 */
data class PullRequestTarget(
    val environmentId: String,
    val projectId: String,
    val repository: String,
    val number: Int,
    val host: String? = null,
) {
    val ref: PullRequestRef get() = PullRequestRef(environmentId, projectId, repository, number, host)

    fun toValues(): Map<String, String> = buildMap {
        put(K_ENV, environmentId)
        put(K_PROJECT, projectId)
        put(K_REPO, repository)
        put(K_NUMBER, number.toString())
        host?.let { put(K_HOST, it) }
    }

    companion object {
        fun of(route: GoatRoute.PullRequest) =
            PullRequestTarget(route.environmentId, route.projectId, route.repository, route.number, route.host)

        fun of(ref: PullRequestRef) = PullRequestTarget(ref.environmentId, ref.projectId, ref.repository, ref.number, ref.host)

        fun from(params: GoatRouteParams): PullRequestTarget? {
            val env = params[K_ENV] ?: return null
            val project = params[K_PROJECT] ?: return null
            val repo = params[K_REPO] ?: return null
            val number = params[K_NUMBER]?.toIntOrNull() ?: return null
            return PullRequestTarget(env, project, repo, number, params[K_HOST])
        }
    }
}

enum class PullRequestReviewMode(val wire: String) { REVIEW("review"), COMMENT("comment") }

enum class PullRequestEditField(val wire: String) { TITLE("title"), BODY("body"), COMMENT("comment") }

/** The comment an edit route carries (a reply loaded page by page is not in the cached activity). */
data class PullRequestEditComment(
    val id: String,
    val kind: PullRequestEditableCommentKind,
    val body: String,
    val authorLogin: String?,
)

/** Builders and readers for each child route. Every reader returns null when a required param is missing. */
object PullRequestRoutes {
    fun pullRequest(target: PullRequestTarget) =
        GoatRoute.PullRequest(target.environmentId, target.projectId, target.repository, target.number, target.host)

    fun files(target: PullRequestTarget, commit: String? = null) =
        GoatRoute.PullRequestFiles(params(target, K_COMMIT to commit))

    fun file(target: PullRequestTarget, path: String, commit: String? = null, line: Int? = null) =
        GoatRoute.PullRequestFile(params(target, K_PATH to path, K_COMMIT to commit, K_LINE to line?.toString()))

    fun discussion(target: PullRequestTarget, discussionId: String) =
        GoatRoute.PullRequestDiscussion(params(target, K_DISCUSSION to discussionId))

    fun review(target: PullRequestTarget, mode: PullRequestReviewMode) =
        GoatRoute.PullRequestReview(params(target, K_MODE to mode.wire))

    fun edit(target: PullRequestTarget, field: PullRequestEditField, comment: PullRequestEditComment? = null) =
        GoatRoute.PullRequestEdit(
            params(
                target,
                K_FIELD to field.wire,
                K_COMMENT_ID to comment?.id,
                K_COMMENT_KIND to comment?.kind?.wire,
                K_COMMENT_BODY to comment?.body,
                K_COMMENT_AUTHOR to comment?.authorLogin,
            ),
        )

    fun reviewers(target: PullRequestTarget) = GoatRoute.PullRequestReviewers(params(target))

    fun labels(target: PullRequestTarget) = GoatRoute.PullRequestLabels(params(target))

    fun inlineComment(
        target: PullRequestTarget,
        path: String,
        position: PullRequestReviewPosition,
        headSha: String,
        code: String,
        oldPath: String? = null,
        draftId: String? = null,
    ) = GoatRoute.PullRequestInlineComment(
        params(
            target,
            K_PATH to path,
            K_OLD_PATH to oldPath,
            K_HEAD_SHA to headSha,
            K_CODE to code,
            K_DRAFT to draftId,
            *positionPairs(position),
        ),
    )

    fun guideStop(target: PullRequestTarget, position: Int, guideHeadSha: String, guideGeneratedAt: String) =
        GoatRoute.PullRequestGuideStop(
            params(target, K_POSITION to position.toString(), K_GUIDE_SHA to guideHeadSha, K_GUIDE_AT to guideGeneratedAt),
        )

    fun filterSearch(
        kind: PullRequestFilterOptionKind,
        environmentId: String?,
        environmentIds: List<String>,
        suggestions: List<String>,
        labelColors: Map<String, String> = emptyMap(),
    ) = GoatRoute.PullRequestFilterSearch(
        GoatRouteParams(
            buildMap {
                put(K_KIND, kind.wire)
                environmentId?.let { put(K_ENV, it) }
                put(K_ENV_IDS, encodeList(environmentIds))
                put(K_SUGGESTIONS, encodeList(suggestions))
                put(K_LABEL_COLORS, encodeList(labelColors.map { (name, color) -> name + PAIR + color }))
            },
        ),
    )

    // Readers.
    fun commit(params: GoatRouteParams): String? = params[K_COMMIT]
    fun path(params: GoatRouteParams): String? = params[K_PATH]
    fun oldPath(params: GoatRouteParams): String? = params[K_OLD_PATH]
    fun line(params: GoatRouteParams): Int? = params[K_LINE]?.toIntOrNull()
    fun discussionId(params: GoatRouteParams): String? = params[K_DISCUSSION]
    fun reviewMode(params: GoatRouteParams): PullRequestReviewMode? =
        PullRequestReviewMode.entries.firstOrNull { it.wire == params[K_MODE] }
    fun editField(params: GoatRouteParams): PullRequestEditField? =
        PullRequestEditField.entries.firstOrNull { it.wire == params[K_FIELD] }
    fun editComment(params: GoatRouteParams): PullRequestEditComment? {
        val id = params[K_COMMENT_ID] ?: return null
        val kind = PullRequestEditableCommentKind.entries.firstOrNull { it.wire == params[K_COMMENT_KIND] } ?: return null
        return PullRequestEditComment(id, kind, params[K_COMMENT_BODY].orEmpty(), params[K_COMMENT_AUTHOR])
    }
    fun headSha(params: GoatRouteParams): String? = params[K_HEAD_SHA]
    fun code(params: GoatRouteParams): String? = params[K_CODE]
    fun draftId(params: GoatRouteParams): String? = params[K_DRAFT]
    fun position(params: GoatRouteParams): PullRequestReviewPosition? {
        val oldLine = params[K_OLD_LINE]?.toIntOrNull()
        val newLine = params[K_NEW_LINE]?.toIntOrNull()
        return when (params[K_POSITION_KIND]) {
            "added" -> newLine?.let { PullRequestReviewPosition.Added(it) }
            "deleted" -> oldLine?.let { PullRequestReviewPosition.Deleted(it) }
            "context" -> {
                val side = PullRequestDiffSide.entries.firstOrNull { it.wire == params[K_SIDE] }
                if (oldLine != null && newLine != null && side != null) {
                    PullRequestReviewPosition.Context(oldLine, newLine, side)
                } else {
                    null
                }
            }
            else -> null
        }
    }
    fun guidePosition(params: GoatRouteParams): Int? = params[K_POSITION]?.toIntOrNull()
    fun guideHeadSha(params: GoatRouteParams): String? = params[K_GUIDE_SHA]
    fun guideGeneratedAt(params: GoatRouteParams): String? = params[K_GUIDE_AT]
    fun filterKind(params: GoatRouteParams): PullRequestFilterOptionKind? =
        PullRequestFilterOptionKind.entries.firstOrNull { it.wire == params[K_KIND] }
    fun filterEnvironmentId(params: GoatRouteParams): String? = params[K_ENV]
    fun filterEnvironmentIds(params: GoatRouteParams): List<String> = decodeList(params[K_ENV_IDS])
    fun filterSuggestions(params: GoatRouteParams): List<String> = decodeList(params[K_SUGGESTIONS])
    fun filterLabelColors(params: GoatRouteParams): Map<String, String> =
        decodeList(params[K_LABEL_COLORS]).mapNotNull { entry ->
            val at = entry.indexOf(PAIR)
            if (at < 0) null else entry.substring(0, at) to entry.substring(at + 1)
        }.toMap()

    private fun positionPairs(position: PullRequestReviewPosition): Array<Pair<String, String?>> = when (position) {
        is PullRequestReviewPosition.Added -> arrayOf(K_POSITION_KIND to "added", K_NEW_LINE to position.newLine.toString())
        is PullRequestReviewPosition.Deleted -> arrayOf(K_POSITION_KIND to "deleted", K_OLD_LINE to position.oldLine.toString())
        is PullRequestReviewPosition.Context -> arrayOf(
            K_POSITION_KIND to "context",
            K_OLD_LINE to position.oldLine.toString(),
            K_NEW_LINE to position.newLine.toString(),
            K_SIDE to position.side.wire,
        )
    }

    private fun params(target: PullRequestTarget, vararg extra: Pair<String, String?>): GoatRouteParams =
        GoatRouteParams(target.toValues() + extra.mapNotNull { (key, value) -> value?.let { key to it } })

    // Unit separators never occur in label names, logins or ids, so a plain split round-trips them.
    private const val ITEM = '\u001F'
    private const val PAIR = '\u001E'

    internal fun encodeList(values: List<String>): String = values.joinToString(ITEM.toString())

    internal fun decodeList(raw: String?): List<String> =
        if (raw.isNullOrEmpty()) emptyList() else raw.split(ITEM)
}

private const val K_ENV = "environmentId"
private const val K_PROJECT = "projectId"
private const val K_REPO = "repository"
private const val K_NUMBER = "number"
private const val K_HOST = "host"
private const val K_COMMIT = "commit"
private const val K_PATH = "path"
private const val K_OLD_PATH = "oldPath"
private const val K_LINE = "line"
private const val K_DISCUSSION = "discussionId"
private const val K_MODE = "mode"
private const val K_FIELD = "field"
private const val K_COMMENT_ID = "commentId"
private const val K_COMMENT_KIND = "commentKind"
private const val K_COMMENT_BODY = "commentBody"
private const val K_COMMENT_AUTHOR = "commentAuthor"
private const val K_HEAD_SHA = "headSha"
private const val K_CODE = "code"
private const val K_DRAFT = "draftId"
private const val K_POSITION_KIND = "positionKind"
private const val K_OLD_LINE = "oldLine"
private const val K_NEW_LINE = "newLine"
private const val K_SIDE = "side"
private const val K_POSITION = "position"
private const val K_GUIDE_SHA = "guideHeadSha"
private const val K_GUIDE_AT = "guideGeneratedAt"
private const val K_KIND = "kind"
private const val K_ENV_IDS = "environmentIds"
private const val K_SUGGESTIONS = "suggestions"
private const val K_LABEL_COLORS = "labelColors"
