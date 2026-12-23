package si.goat.mobile.features.prs.data

import java.net.URI
import java.net.URLDecoder
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.navigation.GoatRoute

/** A pull request, merge request or issue named by its web address. */
data class ForgeLink(
    /** With its port when it has one, as the computer names it. */
    val host: String,
    val repository: String,
    val number: Int,
    val isIssue: Boolean,
) {
    companion object {
        private val PATH = Regex(
            "^/(.+?)/(?:-/)?(pulls?|pull-requests|merge_requests|issues)/([1-9][0-9]*)(?:/.*)?$",
            RegexOption.IGNORE_CASE,
        )

        fun parse(url: String): ForgeLink? {
            val uri = runCatching { URI(url.trim()) }.getOrNull() ?: return null
            val scheme = uri.scheme?.lowercase()
            if ((scheme != "https" && scheme != "http") || uri.rawUserInfo != null) return null
            val host = uri.host?.lowercase()?.takeIf { it.isNotEmpty() } ?: return null
            val match = PATH.find(uri.path.orEmpty()) ?: return null
            val repository = match.groupValues[1]
            val names = repository.split('/')
            if (names.size < 2 || names.any { it.isBlank() || it.any(Char::isWhitespace) }) return null
            // Only GitLab nests repositories; on GitHub a longer path is a file or folder that happens to be called "pull".
            if (host.removePrefix("www.") == "github.com" && names.size != 2) return null
            return ForgeLink(
                host = if (uri.port > 0) "$host:${uri.port}" else host.removePrefix("www."),
                repository = repository,
                number = match.groupValues[3].toIntOrNull() ?: return null,
                isIssue = match.groupValues[2].equals("issues", ignoreCase = true),
            )
        }
    }
}

/** The part of a pull request its address points at (packages/shared/src/pullRequestAnchor.ts). */
sealed interface PullRequestAnchor {
    /** The changed files, or those of one [commit]. */
    data class Code(val commit: String? = null) : PullRequestAnchor
    data object Commits : PullRequestAnchor
    data object Checks : PullRequestAnchor

    /** A comment, review or discussion, named as in the fragment of its own address. */
    data class Timeline(val anchor: String) : PullRequestAnchor

    companion object {
        private val TAB = Regex("/(?:pulls?|merge_requests)/[0-9]+/([a-z]+)(?:/(.*))?$", RegexOption.IGNORE_CASE)
        private val SHA = Regex("[a-f0-9]{40}", RegexOption.IGNORE_CASE)
        private val DIFF = Regex("diff-[a-f0-9]+(?:[LR][0-9]+(?:-[LR][0-9]+)?)?|[a-f0-9]{40}(?:_[0-9]+_[0-9]+)?", RegexOption.IGNORE_CASE)
        private val TIMELINE = Regex(
            "(?:issuecomment-|pullrequestreview-|discussion_r|r|commitcomment-|event-|note_|comment-)[0-9]+|" +
                "discussion-diff-[0-9]+(?:[LR][0-9]+(?:-[LR][0-9]+)?)?",
            RegexOption.IGNORE_CASE,
        )
        private val DISCUSSION = Regex("^(?:r|discussion-diff-)([0-9]+)(?:[LR][0-9]+(?:-[LR][0-9]+)?)?$", RegexOption.IGNORE_CASE)

        fun parse(url: String?): PullRequestAnchor? {
            val uri = runCatching { URI(url.orEmpty().trim()) }.getOrNull() ?: return null
            val fragment = fragment(url)
            return when {
                DIFF.matches(fragment) -> Code()
                TIMELINE.matches(fragment) -> Timeline(normalize(fragment))
                else -> tab(uri.path.orEmpty())
            }
        }

        private fun tab(path: String): PullRequestAnchor? {
            val match = TAB.find(path) ?: return null
            val rest = match.groupValues[2].trimEnd('/')
            return when (match.groupValues[1].lowercase()) {
                "files", "changes", "diffs" -> Code()
                "commits" -> if (rest.isEmpty()) Commits else rest.takeIf(SHA::matches)?.let { Code(it) }
                "checks", "pipelines" -> if (rest.isEmpty()) Checks else null
                else -> null
            }
        }

        private fun fragment(url: String?): String {
            val raw = url.orEmpty().substringAfter('#', "")
            return runCatching { URLDecoder.decode(raw, "UTF-8") }.getOrDefault(raw)
        }

        private fun normalize(anchor: String): String =
            DISCUSSION.find(anchor)?.let { "discussion_r${it.groupValues[1]}" } ?: anchor

        /** True when [url] is the address of the comment [anchor] names. */
        fun matches(anchor: String, url: String?): Boolean = !url.isNullOrEmpty() && normalize(fragment(url)).equals(anchor, ignoreCase = true)
    }
}

/** Where a comment address leads inside the activity: to its discussion, or to its own row. */
sealed interface PullRequestAnchorTarget {
    data class Discussion(val threadId: String) : PullRequestAnchorTarget
    data class Comment(val commentId: String) : PullRequestAnchorTarget
}

fun PullRequestActivity.locate(anchor: String): PullRequestAnchorTarget? {
    comments.firstOrNull { PullRequestAnchor.matches(anchor, it.url) }?.let { return PullRequestAnchorTarget.Comment(it.id) }
    val thread = conversationThreads.firstOrNull { thread ->
        thread.comments.any { PullRequestAnchor.matches(anchor, it.url) }
    } ?: conversationThreads.firstOrNull { thread ->
        // A review without text of its own shows only as the line comments it posted.
        thread.comments.any { PullRequestAnchor.matches(anchor, it.reviewUrl) }
    }
    return thread?.let { PullRequestAnchorTarget.Discussion(it.id) }
}

/** Opens forge addresses inside the app (packages/goat2-client/runtime/changeRequestLinks.ts resolveChangeRequestLinkTarget). */
object ForgeLinks {
    /**
     * The route for [url] in [environmentId], or null for the browser. The project it came from is tried first, then one with the
     * same repository, then any project on the same host, which the computer can read other repositories through.
     */
    fun route(url: String, environmentId: String, projectId: String, projects: List<NewTaskProject>): GoatRoute? {
        val link = ForgeLink.parse(url) ?: return null
        val candidates = projects.filter { it.environmentId == environmentId && !it.isArchived && it.repositoryKey != null }
            .sortedByDescending { it.id == projectId }
        val project = candidates.firstOrNull { it.repositoryKey.equals("${link.host}/${link.repository}", ignoreCase = true) }
            ?: candidates.firstOrNull { it.repositoryKey.orEmpty().startsWith("${link.host}/", ignoreCase = true) }
            ?: return null
        return if (link.isIssue) {
            GoatRoute.IssueDetail(environmentId, project.id, link.host, link.repository, link.number)
        } else {
            GoatRoute.PullRequest(environmentId, project.id, link.repository, link.number)
        }
    }

    /** The host of a pull request: its own, else the one of its project's repository, else GitHub. */
    fun hostOf(ref: PullRequestRef, projects: List<NewTaskProject>): String =
        ref.host?.trim()?.ifEmpty { null }
            ?: projects.firstOrNull { it.environmentId == ref.environmentId && it.id == ref.projectId }
                ?.repositoryKey?.substringBefore('/', "")?.takeIf { '.' in it || ':' in it }
            ?: "github.com"
}

/** The place inside a pull request that a tapped address asked for, until the screen of that pull request goes there. */
internal object PullRequestAnchorRequests {
    private val _pending = MutableStateFlow<Map<GoatRoute.PullRequest, PullRequestAnchor>>(emptyMap())
    val pending: StateFlow<Map<GoatRoute.PullRequest, PullRequestAnchor>> = _pending.asStateFlow()

    fun offer(route: GoatRoute.PullRequest, url: String) {
        val anchor = PullRequestAnchor.parse(url)
        _pending.update { if (anchor == null) it - route else it + (route to anchor) }
    }

    /** The screen replaced [from] with the same pull request on another machine. */
    fun move(from: GoatRoute.PullRequest, to: GoatRoute.PullRequest) = _pending.update { all ->
        all[from]?.let { all - from + (to to it) } ?: all
    }

    fun done(route: GoatRoute.PullRequest) = _pending.update { it - route }
}
