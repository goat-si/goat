package si.goat.mobile.features.git

import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.features.pullrequests.data.PullRequestCoreCalls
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
    val link = links.firstOrNull { it.url == url } ?: return null
    val projectId = link.projectId ?: return null
    return GoatRoute.PullRequest(ref.environmentId, projectId, link.repository, link.number)
}

/**
 * Opens a resolved pull request. From the Git overview sheet it replaces the sheet, so Back returns to the thread
 * (RN GitOverviewSheet.tsx:118-121, native/useOpenPullRequest.ts:40-41); anywhere else it is pushed.
 */
fun GoatNavigator.openPullRequestRoute(route: GoatRoute.PullRequest): Boolean =
    if (topRoute is GoatRoute.GitOverview) replace(route) else push(route)
