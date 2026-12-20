package si.goat.mobile.features.git

import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.data.PullRequestCoreCalls
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef

/**
 * The in-app `PullRequest` route for one of a thread's pull requests, or null when the browser should open it
 * (RN `useOpenPullRequest` -> `nativePullRequestDestination`, native/useOpenPullRequest.ts:23-44). RN takes the
 * project from the thread; the Android client exposes it on lane A7's thread pull request links, so the URL is
 * looked up there. No project, no matching link or a failed load means the browser.
 */
suspend fun resolveThreadPullRequestRoute(
    prCalls: PullRequestCoreCalls,
    ref: GoatThreadRef,
    url: String,
): GoatRoute.PullRequest? {
    val links = (prCalls.loadThreadPullRequests(ref.environmentId, ref.threadId) as? CoreValueResult.Success)?.value
        ?: return null
    links.firstOrNull { it.url == url }?.let { link ->
        val projectId = link.projectId ?: return null
        return GoatRoute.PullRequest(ref.environmentId, projectId, link.repository, link.number)
    }
    // RN resolves any change request of the thread's project repository; the project comes from a linked pull
    // request in the same repository (the thread's project).
    val (repository, number) = parsePullRequestUrl(url) ?: return null
    val projectId = links.firstOrNull { it.repository.equals(repository, ignoreCase = true) && it.projectId != null }
        ?.projectId ?: return null
    return GoatRoute.PullRequest(ref.environmentId, projectId, repository, number)
}

/** `owner/repo` and the number of a GitHub pull request or GitLab merge request URL, else null. */
internal fun parsePullRequestUrl(url: String): Pair<String, Int>? {
    val match = Regex("""^https?://[^/]+/(.+?)/(?:-/)?(?:pull|merge_requests)/(\d+)(?:[/?#].*)?$""").find(url.trim())
        ?: return null
    val number = match.groupValues[2].toIntOrNull() ?: return null
    return match.groupValues[1] to number
}

/**
 * Opens a resolved pull request. From the Git overview sheet it replaces the sheet, so Back returns to the thread
 * (RN GitOverviewSheet.tsx:118-121, native/useOpenPullRequest.ts:40-41); anywhere else it is pushed.
 */
fun GoatNavigator.openPullRequestRoute(route: GoatRoute.PullRequest): Boolean =
    if (topRoute is GoatRoute.GitOverview) replace(route) else push(route)
