package si.goat.mobile.features.git

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.features.pullrequests.data.PullRequestCoreCalls
import si.goat.mobile.features.pullrequests.data.ThreadPullRequestLink
import si.goat.mobile.features.pullrequests.data.ThreadPullRequestLinkSource
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef

/**
 * N8-301: a pull request opened from the Git overview (linked row, Open PR, the git toast) opens that pull request
 * (RN LinkedPullRequestList.tsx:85-94 -> useOpenPullRequest.ts), never the thread's PR list.
 */
class GitPullRequestRouteTest {
    private val ref = GoatThreadRef("env-1", "thread-1")
    private val url = "https://github.com/goat-si/goat/pull/42"

    private fun calls(result: CoreValueResult<List<ThreadPullRequestLink>>) = object : PullRequestCoreCalls {
        override suspend fun loadThreadPullRequests(environmentId: String, threadId: String) = result
    }

    private fun link(projectId: String?, linkUrl: String = url) = ThreadPullRequestLink(
        url = linkUrl,
        provider = "github",
        repository = "goat-si/goat",
        number = 42,
        projectId = projectId,
        source = ThreadPullRequestLinkSource.MANUAL,
        watching = false,
        snapshot = null,
    )

    @Test
    fun aLinkedPullRequestWithItsProjectOpensThePullRequestRoute() = runTest {
        val route = resolveThreadPullRequestRoute(calls(CoreValueResult.Success(listOf(link("proj-1")))), ref, url)
        assertEquals(GoatRoute.PullRequest("env-1", "proj-1", "goat-si/goat", 42), route)
    }

    @Test
    fun noProjectNoMatchingLinkOrAFailedLoadFallsBackToTheBrowser() = runTest {
        assertNull(resolveThreadPullRequestRoute(calls(CoreValueResult.Success(listOf(link(null)))), ref, url))
        assertNull(
            resolveThreadPullRequestRoute(
                calls(CoreValueResult.Success(listOf(link("proj-1", "https://github.com/goat-si/goat/pull/7")))),
                ref,
                url,
            ),
        )
        assertNull(resolveThreadPullRequestRoute(calls(CoreValueResult.Failure("not attached")), ref, url))
    }
}
