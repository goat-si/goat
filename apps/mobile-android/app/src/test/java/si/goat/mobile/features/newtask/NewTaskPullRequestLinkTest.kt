package si.goat.mobile.features.newtask

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.NewTaskCatalog
import si.goat.mobile.core.NewTaskConnectionPhase
import si.goat.mobile.core.NewTaskEnvironment
import si.goat.mobile.core.NewTaskProject
import si.goat.mobile.core.NewTaskPullRequestHead
import si.goat.mobile.core.NewTaskWorkspaceMode
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.ui.features.thread.ThreadDraftStore

/** Review finding 10: a pull-request link uses the host lookups (usePromptLinkResolver.ts:116-185, 293-323). */
class NewTaskPullRequestLinkTest {
    private val catalog = NewTaskCatalog(
        attached = true,
        hasConnections = true,
        hasLoadedProjects = true,
        environments = listOf(
            NewTaskEnvironment("mac", "Mac", NewTaskConnectionPhase.CONNECTED),
            NewTaskEnvironment("linux", "Linux", NewTaskConnectionPhase.CONNECTED),
            NewTaskEnvironment("laptop", "Laptop", NewTaskConnectionPhase.OFFLINE),
        ),
        projects = listOf(
            NewTaskProject("mac", "goat", "goat", "/Users/a/goat", repositoryKey = "github.com/goat-si/goat"),
            NewTaskProject("linux", "goat", "goat", "/home/a/goat", repositoryKey = "github.com/goat-si/goat"),
            NewTaskProject("laptop", "goat", "goat", "/Users/b/goat", repositoryKey = "github.com/goat-si/goat"),
        ),
    )

    private class LookupClient(base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base {
        val threadLookups = mutableListOf<String>()
        var threadOn: Map<String, String> = emptyMap()
        var head: CoreValueResult<NewTaskPullRequestHead> = CoreValueResult.Failure("not found")

        override suspend fun findPullRequestThread(environmentId: String, projectId: String, repository: String, number: Int): CoreValueResult<String?> {
            threadLookups += environmentId
            return CoreValueResult.Success(threadOn[environmentId])
        }

        override suspend fun loadPullRequestHead(environmentId: String, projectId: String, repository: String, number: Int) = head
    }

    private fun linkTo(params: Map<String, String>) = resolvePromptLink(params, catalog, emptyList()) as PromptLinkResolution.OpenDraft

    @Test
    fun aPullRequestWithALinkedThreadOpensThatThreadAndAsksOnlyConnectedMachines() = runTest {
        val client = LookupClient().apply { threadOn = mapOf("linux" to "t-42") }
        val plan = planPullRequestLink(client, catalog, linkTo(mapOf("pr" to "goat-si/goat#42", "prompt" to "Review it")))
        assertEquals(PullRequestLinkPlan.OpenThread(GoatThreadRef("linux", "t-42"), LinkedPrompt("Review it", 0)), plan)
        assertEquals(listOf("mac", "linux"), client.threadLookups)
    }

    @Test
    fun withoutAThreadTheDraftStartsAWorktreeFromThePullRequestsHead() = runTest {
        val client = LookupClient().apply {
            head = CoreValueResult.Success(NewTaskPullRequestHead("fix/relay", "https://github.com/goat-si/goat/pull/42"))
        }
        val plan = planPullRequestLink(client, catalog, linkTo(mapOf("pr" to "goat-si/goat#42"))) as PullRequestLinkPlan.OpenDraft
        assertEquals("PR #42", plan.title)
        assertEquals(NewTaskPullRequestHead("fix/relay", "https://github.com/goat-si/goat/pull/42"), plan.head)
        assertNull(plan.notice)
        val store = NewTaskFlowStore()
        plan.prefill(store, "r1")
        val state = store.get("r1")
        assertEquals(NewTaskWorkspaceMode.WORKTREE, state.workspaceMode)
        assertEquals("fix/relay", state.selectedBranch)
        assertEquals("From PR #42", newTaskBranchLabel(state.selectedBranch, state.startFromOrigin, state.workspaceMode, state.pullRequestReference))
    }

    @Test
    fun onlyAFailedHeadLookupSaysThePullRequestCouldNotBeLoaded() = runTest {
        val plan = planPullRequestLink(LookupClient(), catalog, linkTo(mapOf("pr" to "goat-si/goat#42", "prompt" to "x"))) as PullRequestLinkPlan.OpenDraft
        assertNull(plan.head)
        assertEquals(42, plan.notice?.pullRequestUnavailable)
        val plain = planPullRequestLink(LookupClient(), catalog, linkTo(mapOf("prompt" to "x", "repo" to "goat-si/goat"))) as PullRequestLinkPlan.OpenDraft
        assertNull(plain.notice?.pullRequestUnavailable)
    }

    @Test
    fun aLinkedPromptFillsAnEmptyThreadDraftKeepsAnEqualOneAndAsksOtherwise() {
        val drafts = ThreadDraftStore()
        assertEquals(LinkedThreadDraftAction.FILL, linkedThreadDraftAction(drafts.get("t1").draftText, "Review it"))
        fillThreadDraft(drafts, "t1", "Review it")
        assertEquals("Review it", drafts.get("t1").draftText)
        assertEquals(LinkedThreadDraftAction.KEEP, linkedThreadDraftAction(drafts.get("t1").draftText, "Review it"))
        assertEquals(LinkedThreadDraftAction.ASK, linkedThreadDraftAction("my notes", "Review it"))
    }
}
