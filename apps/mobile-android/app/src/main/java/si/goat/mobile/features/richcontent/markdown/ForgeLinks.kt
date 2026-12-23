package si.goat.mobile.features.richcontent.markdown

import java.util.Locale
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.git.LiveHostRuntimeRegistry
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.git.openPullRequestRoute
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute

/** A pull request, merge request or issue on GitHub, GitLab, Gitea or Bitbucket named by a web address. */
internal data class ForgeLink(val host: String, val repository: String, val number: Int, val isIssue: Boolean) {
    /** The key projects carry for their repository, e.g. `github.com/owner/name`. */
    val repositoryKey: String get() = "$host/$repository".lowercase(Locale.ROOT)
}

internal object ForgeLinks {
    /** `/pull/7`, `/pull/7/files#diff-1`, `/-/merge_requests/7`, `/issues/7#issuecomment-1` and `/-/issues/7?x=1`. */
    private val ADDRESS = Regex(
        """^https?://(?:www\.)?([A-Za-z0-9.-]+(?::\d+)?)/([^\s?#]+?)/(?:-/)?(pull|pulls|pull-requests|merge_requests|issues)/(\d{1,9})(?:[/?#]\S*)?$""",
        RegexOption.IGNORE_CASE,
    )
    private val REPOSITORY = Regex("""^[\w.-]+(?:/[\w.-]+)+$""")

    fun parse(url: String): ForgeLink? {
        val match = ADDRESS.matchEntire(url.trim()) ?: return null
        val (host, repository, kind, number) = match.destructured
        if (!REPOSITORY.matches(repository)) return null
        return ForgeLink(host.lowercase(Locale.ROOT), repository, number.toIntOrNull()?.takeIf { it > 0 } ?: return null, kind.equals("issues", ignoreCase = true))
    }

    /**
     * The screen for [url] in the thread of [scope], or null when the browser should open it. As RN's
     * `nativePullRequestDestination`: the project with that repository, else the thread's own project when it is on the same
     * forge. A project whose repository is unknown opens only the pull request its thread is linked to.
     */
    fun route(scope: RichContentScope?, url: String): GoatRoute? {
        val link = parse(url) ?: return null
        val client = scope?.host as? GoatCoreClient ?: return null
        val environmentId = scope.environmentId.takeIf { it.isNotBlank() } ?: return null
        val thread = threadMetadata(client, environmentId, scope.threadId)
        val repositories = repositoriesByProject(client, environmentId)
        val projectId = thread?.projectId?.takeIf { it.isNotBlank() && repositories[it] == link.repositoryKey }
            ?: repositories.entries.firstOrNull { it.value == link.repositoryKey }?.key
            ?: thread?.projectId?.takeIf { it.isNotBlank() && belongsTo(link, url, repositories[it], thread) }
            ?: return null
        return if (link.isIssue) {
            GoatRoute.IssueDetail(environmentId, projectId, link.host, link.repository, link.number)
        } else {
            GoatRoute.PullRequest(environmentId, projectId, link.repository, link.number, host = link.host, navigationUrl = url)
        }
    }

    /** True when a screen of the app took [url]. */
    fun open(navigator: GoatNavigator, scope: RichContentScope?, url: String): Boolean {
        val route = route(scope, url) ?: return false
        if (!navigator.canDraw(route)) return false
        return if (route is GoatRoute.PullRequest) navigator.openPullRequestRoute(route) else navigator.push(route)
    }

    private fun belongsTo(link: ForgeLink, url: String, projectRepository: String?, thread: ThreadListItemMetadata): Boolean {
        if (projectRepository != null) return projectRepository.substringBefore('/') == link.host
        val linked = thread.prUrl?.let(::parse) ?: return false
        return linked.host == link.host && linked.repository.equals(link.repository, ignoreCase = true) || thread.prUrl == url
    }

    /** The New Task catalog can leave the repository out; the project records behind it have it. */
    private fun repositoriesByProject(client: GoatCoreClient, environmentId: String): Map<String, String> {
        val listed = client.newTaskCatalog.value.projects.filter { it.environmentId == environmentId }.map { it.id to it.repositoryKey }
        // An archived project counts only when no other has the repository.
        val records = LiveHostRuntimeRegistry.resolve(client)?.frames?.projectsForEnvironment(environmentId).orEmpty()
            .sortedBy { it.archived }.map { it.id to it.repositoryKey }
        return (records + listed).mapNotNull { (id, key) -> normalized(key)?.let { id to it } }.toMap()
    }

    private fun normalized(repositoryKey: String?): String? =
        repositoryKey?.trim()?.trim('/')?.removeSuffix(".git")?.lowercase(Locale.ROOT)?.takeIf { it.count { c -> c == '/' } >= 2 }

    private fun threadMetadata(client: GoatCoreClient, environmentId: String, threadId: String?): ThreadListItemMetadata? {
        val raw = threadId?.takeIf { it.isNotBlank() } ?: return null
        val all = (client as? ThreadsListClient)?.threadsListMetadata?.value ?: return null
        return all[client.threadKey(environmentId, raw)] ?: all[HostScopedThreadId.format(environmentId, raw)] ?: all[raw]
    }
}
