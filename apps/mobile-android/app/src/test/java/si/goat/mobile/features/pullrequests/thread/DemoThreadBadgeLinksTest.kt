package si.goat.mobile.features.pullrequests.thread

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.models.PullRequestBadgeState
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestTarget

/**
 * Emulator walk after #6701: a demo thread's row badge (ThreadsComponents) and its Linked pull requests sheet read
 * the same pull requests. For every demo thread with a badge, the badge's pull request is one of the thread's links,
 * in the badge's state, and opens in the app on the thread's machine (RN ThreadPullRequestsSheet.tsx:29-31).
 */
class DemoThreadBadgeLinksTest {
    private fun PullRequestBadgeState.matches(state: PullRequestState, isDraft: Boolean): Boolean = when (this) {
        PullRequestBadgeState.OPEN -> state == PullRequestState.OPEN && !isDraft
        PullRequestBadgeState.DRAFT -> state == PullRequestState.OPEN && isDraft
        PullRequestBadgeState.MERGED -> state == PullRequestState.MERGED
        PullRequestBadgeState.CLOSED -> state == PullRequestState.CLOSED
    }

    @Test
    fun everyDemoThreadBadgeIsOneOfItsLinkedPullRequests() = runTest {
        val client = PreviewGoatCoreClient()
        client.loadMoreThreads()
        val badged = client.workspace.value.threads.filter { it.pullRequestNumber != null }
        assertEquals(setOf(6423, 6396, 6350, 6312), badged.map { it.pullRequestNumber }.toSet())
        for (thread in badged) {
            val links = client.loadThreadPullRequests(thread.environmentId, thread.id)
            assertTrue("${thread.title}: links load", links is CoreValueResult.Success)
            val link = (links as CoreValueResult.Success).value.singleOrNull { it.url == thread.pullRequestUrl }
            checkNotNull(link) { "${thread.title}: badge #${thread.pullRequestNumber} must have one matching link" }
            assertEquals(thread.pullRequestNumber, link.number)
            val snapshot = checkNotNull(link.snapshot)
            assertTrue(thread.title, checkNotNull(thread.pullRequestState).matches(snapshot.state, snapshot.isDraft))
            val target = PullRequestTarget(thread.environmentId, checkNotNull(link.projectId), link.repository, link.number)
            val detail = client.loadPullRequestDetail(target.ref)
            assertTrue("${thread.title}: #${link.number} opens in the app", detail is CoreValueResult.Success)
            assertEquals(link.url, (detail as CoreValueResult.Success).value.url)
            assertEquals(snapshot.state, detail.value.state)
        }
    }
}
