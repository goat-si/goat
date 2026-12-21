package si.goat.mobile.features.pullrequests.detail

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PreviewPullRequestFixtures
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestCheck
import si.goat.mobile.features.prs.data.PullRequestCheckStatus
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestLinkedThread
import si.goat.mobile.features.prs.data.PullRequestMergeability
import si.goat.mobile.features.prs.data.PullRequestReaction
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestStack
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestViewerPermissions
import si.goat.mobile.features.prs.detail.PullRequestAgentLogic
import si.goat.mobile.features.prs.detail.PullRequestAgentTask
import si.goat.mobile.features.prs.detail.PullRequestChecksLogic
import si.goat.mobile.features.prs.detail.PullRequestReactionsLogic
import si.goat.mobile.features.prs.detail.PullRequestStackLogic

class PullRequestStackAndAgentLogicTest {
    private val prTerm = ChangeRequestTerminology.forProvider("github")
    private val mrTerm = ChangeRequestTerminology.forProvider("gitlab")

    private fun detail(
        provider: String = "github",
        state: PullRequestState = PullRequestState.OPEN,
        mergeability: PullRequestMergeability = PullRequestMergeability.MERGEABLE,
    ) = PullRequestDetail(
        provider = provider,
        capabilities = PreviewPullRequestFixtures.githubCapabilities,
        viewerPermissions = PullRequestViewerPermissions(
            actions = PullRequestAction.entries.toList(),
            comment = true,
            resolve = true,
            verdicts = emptyList(),
            requestReviewers = true,
        ),
        projectId = "proj-goat",
        projectTitle = "goat",
        workspaceRoot = "/workspace/goat",
        repository = "goat-si/goat",
        number = 6537,
        title = "Android PR detail",
        body = "",
        url = "https://github.com/goat-si/goat/pull/6537",
        author = PreviewPullRequestFixtures.actors.first(),
        state = state,
        isDraft = false,
        mergeability = mergeability,
        additions = 10,
        deletions = 5,
        changedFiles = 2,
        headBranch = "feat/detail",
        baseBranch = "main",
        createdAt = "2026-12-18T00:00:00Z",
        updatedAt = "2026-12-19T00:00:00Z",
        mergedAt = null,
        closedAt = null,
        reviewers = emptyList(),
        labels = emptyList(),
        checks = emptyList(),
        mergeMethodsAllowed = emptySet(),
    )

    @Test
    fun agentActionsFollowRnDisabledRulesIncludingWatch() {
        val openClean = detail(state = PullRequestState.OPEN, mergeability = PullRequestMergeability.MERGEABLE)
        val actionsWithWatch = PullRequestAgentLogic.actions(openClean, canWatch = true)
        assertEquals(
            listOf("Ask a question", "Explain this PR", "Address feedback", "Resolve conflicts", "Watch PR"),
            actionsWithWatch.map { it.title },
        )
        assertFalse(actionsWithWatch.first { it.task == PullRequestAgentTask.ASK }.disabled)
        assertFalse(actionsWithWatch.first { it.task == PullRequestAgentTask.EXPLAIN }.disabled)
        assertFalse(actionsWithWatch.first { it.task == PullRequestAgentTask.FEEDBACK }.disabled)
        assertTrue(actionsWithWatch.first { it.task == PullRequestAgentTask.CONFLICTS }.disabled)
        assertFalse(actionsWithWatch.first { it.task == PullRequestAgentTask.WATCH }.disabled)

        val actionsWithoutWatch = PullRequestAgentLogic.actions(openClean, canWatch = false)
        assertTrue(actionsWithoutWatch.first { it.task == PullRequestAgentTask.WATCH }.disabled)

        val conflicting = detail(state = PullRequestState.OPEN, mergeability = PullRequestMergeability.CONFLICTING)
        assertFalse(PullRequestAgentLogic.actions(conflicting, canWatch = true).first { it.task == PullRequestAgentTask.CONFLICTS }.disabled)

        val closed = detail(state = PullRequestState.CLOSED, mergeability = PullRequestMergeability.CONFLICTING)
        val closedActions = PullRequestAgentLogic.actions(closed, canWatch = true)
        assertFalse(closedActions.first { it.task == PullRequestAgentTask.EXPLAIN }.disabled)
        assertTrue(closedActions.first { it.task == PullRequestAgentTask.FEEDBACK }.disabled)
        assertTrue(closedActions.first { it.task == PullRequestAgentTask.CONFLICTS }.disabled)
        assertTrue(closedActions.first { it.task == PullRequestAgentTask.WATCH }.disabled)

        val gitlabOpen = detail(provider = "gitlab")
        val mrActions = PullRequestAgentLogic.actions(gitlabOpen, canWatch = true)
        assertEquals("Explain this MR", mrActions.first { it.task == PullRequestAgentTask.EXPLAIN }.title)
        assertEquals("Watch MR", mrActions.first { it.task == PullRequestAgentTask.WATCH }.title)
    }

    @Test
    fun appendPromptReplacesPreviousPromptAndAvoidsDuplicates() {
        val explain = PullRequestAgentLogic.prompt(PullRequestAgentTask.EXPLAIN, prTerm)
        val watch = PullRequestAgentLogic.prompt(PullRequestAgentTask.WATCH, prTerm)
        assertTrue(watch.contains("GOAT's pull request watch"))
        assertEquals(explain, PullRequestAgentLogic.appendPrompt("", PullRequestAgentTask.EXPLAIN, prTerm))
        assertEquals(
            "Notes\n\n$explain",
            PullRequestAgentLogic.appendPrompt("Notes", PullRequestAgentTask.EXPLAIN, prTerm),
        )
        assertEquals(
            "Notes\n\n$watch",
            PullRequestAgentLogic.appendPrompt("Notes\n\n$explain", PullRequestAgentTask.WATCH, prTerm, explain),
        )
        assertEquals(
            "Notes\n\n$watch",
            PullRequestAgentLogic.appendPrompt("Notes\n\n$watch", PullRequestAgentTask.WATCH, prTerm),
        )
        assertTrue(PullRequestAgentLogic.prompt(PullRequestAgentTask.WATCH, mrTerm).contains("Watch this merge request"))
    }

    @Test
    fun agentThreadResolutionMatchesRn() {
        val active = PullRequestLinkedThread("t1", "proj-goat", "Work on PR")
        val settled = PullRequestLinkedThread("t2", "proj-goat", "Old review", settled = true)
        val archived = PullRequestLinkedThread("t3", "proj-goat", "Archived", archivedAt = "2026-12-18T00:00:00Z")

        assertEquals(active, PullRequestAgentLogic.defaultThread(listOf(active)))
        assertNull(PullRequestAgentLogic.defaultThread(listOf(settled)))
        assertNull(PullRequestAgentLogic.defaultThread(listOf(archived)))
        assertNull(PullRequestAgentLogic.defaultThread(listOf(active, settled)))
        assertEquals(settled, PullRequestAgentLogic.defaultThread(listOf(active, settled), "t2"))

        val menu = PullRequestAgentLogic.androidThreadMenuItems(listOf(active, settled, archived), PullRequestAgentTask.WATCH, canAsk = true)
        assertEquals("Start a new thread", menu[0].title)
        assertEquals("Work on PR", menu[1].title)
        assertEquals("Continue thread", menu[1].subtitle)
        assertEquals("Archived", menu[2].title)
        assertFalse(menu[2].enabled)
        assertEquals("Settled: Old review", menu[3].title)
    }

    @Test
    fun stackMergeChecksDraftsClosedAndHeads() {
        val stack = PullRequestStack(
            id = "s1",
            number = 10,
            url = "https://github.com/goat-si/goat/pull/10",
            base = "main",
            layers = listOf(
                PullRequestStack.Layer(10, "stack/1", PullRequestState.MERGED, "Base", headSha = "sha1"),
                PullRequestStack.Layer(11, "stack/2", PullRequestState.OPEN, "Middle", headSha = "sha2"),
                PullRequestStack.Layer(12, "stack/3", PullRequestState.OPEN, "Top", headSha = "sha3"),
            ),
        )
        val ok = PullRequestStackLogic.mergeScope(stack, 12, prTerm)
        assertEquals(3, ok.position)
        assertEquals(listOf(11, 12), ok.layers.map { it.number })
        assertNull(ok.reason)

        val draftStack = stack.copy(layers = stack.layers.map { if (it.number == 11) it.copy(isDraft = true) else it })
        assertEquals(
            "Mark every layer being merged ready for review.",
            PullRequestStackLogic.mergeScope(draftStack, 12, prTerm).reason,
        )

        val missingSha = stack.copy(layers = stack.layers.map { if (it.number == 12) it.copy(headSha = null) else it })
        assertEquals(
            "Refresh the stack to load its latest revisions before merging.",
            PullRequestStackLogic.mergeScope(missingSha, 12, prTerm).reason,
        )

        assertTrue(PullRequestStackLogic.singleMergeAllowed(supportsStackActions = false, hasStack = false, isFresh = false))
        assertFalse(PullRequestStackLogic.singleMergeAllowed(supportsStackActions = true, hasStack = true, isFresh = true))
        assertTrue(PullRequestStackLogic.singleMergeAllowed(supportsStackActions = true, hasStack = false, isFresh = true))
    }

    @Test
    fun checksIntervalAndOptimisticReactionsMatchRn() {
        assertEquals(45_000L, PullRequestChecksLogic.refreshIntervalMs(emptyList()))
        assertEquals(
            45_000L,
            PullRequestChecksLogic.refreshIntervalMs(listOf(PullRequestCheck("ci", PullRequestCheckStatus.PENDING))),
        )
        assertEquals(
            60_000L,
            PullRequestChecksLogic.refreshIntervalMs(listOf(PullRequestCheck("ci", PullRequestCheckStatus.SUCCESS))),
        )

        val base = listOf(PullRequestReaction(PullRequestReactionContent.THUMBS_UP, 2, listOf("mina", "leo"), false))
        val applied = PullRequestReactionsLogic.applyPending(
            base,
            mapOf(
                PullRequestReactionContent.THUMBS_UP to true,
                PullRequestReactionContent.ROCKET to true,
            ),
        )
        assertEquals(2, applied.size)
        assertEquals(3, applied[0].count)
        assertTrue(applied[0].viewerHasReacted)
        assertEquals("You, mina, and leo reacted with thumbs up emoji", PullRequestReactionsLogic.tooltip(applied[0]))
        assertEquals(1, applied[1].count)
        assertEquals(PullRequestReactionContent.ROCKET, applied[1].content)
    }
}
