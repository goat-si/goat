package si.goat.mobile.features.pullrequests.detail

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.pullrequests.data.ChangeRequestTerminology
import si.goat.mobile.features.pullrequests.data.PreviewPullRequestFixtures
import si.goat.mobile.features.pullrequests.data.PullRequestAction
import si.goat.mobile.features.pullrequests.data.PullRequestCapabilities
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestMergeMethod
import si.goat.mobile.features.pullrequests.data.PullRequestMergeability
import si.goat.mobile.features.pullrequests.data.PullRequestState
import si.goat.mobile.features.pullrequests.data.PullRequestUpdateMethod
import si.goat.mobile.features.pullrequests.data.PullRequestViewerPermissions

class PullRequestActionsLogicTest {
    private val prTerm = ChangeRequestTerminology.forProvider("github")
    private val mrTerm = ChangeRequestTerminology.forProvider("gitlab")

    private fun sampleDetail(
        provider: String = "github",
        state: PullRequestState = PullRequestState.OPEN,
        isDraft: Boolean = false,
        mergeability: PullRequestMergeability = PullRequestMergeability.MERGEABLE,
        autoMergeEnabled: Boolean? = false,
        autoMergeMethod: PullRequestMergeMethod? = null,
        workflowApprovalsRequired: Int? = null,
        capabilities: PullRequestCapabilities = PreviewPullRequestFixtures.githubCapabilities,
        viewerPermissions: PullRequestViewerPermissions = PullRequestViewerPermissions(
            actions = PullRequestAction.entries.toList(),
            comment = true,
            resolve = true,
            verdicts = emptyList(),
            requestReviewers = true,
            updateMethods = PullRequestUpdateMethod.entries.toList(),
            labels = true,
            editChangeRequest = true,
            maintainerEdits = true,
        ),
        mergeMethodsAllowed: Set<PullRequestMergeMethod> = setOf(
            PullRequestMergeMethod.MERGE,
            PullRequestMergeMethod.SQUASH,
            PullRequestMergeMethod.REBASE,
        ),
    ) = PullRequestDetail(
        provider = provider,
        capabilities = capabilities,
        viewerPermissions = viewerPermissions,
        projectId = "proj-goat",
        projectTitle = "goat",
        workspaceRoot = "/workspace/goat",
        repository = "goat-si/goat",
        number = 6537,
        title = "Android PR detail",
        body = "Body",
        url = "https://github.com/goat-si/goat/pull/6537",
        author = PreviewPullRequestFixtures.actors.first(),
        state = state,
        isDraft = isDraft,
        mergeability = mergeability,
        additions = 100,
        deletions = 20,
        changedFiles = 4,
        headBranch = "feat/detail",
        baseBranch = "main",
        createdAt = "2026-12-18T00:00:00Z",
        updatedAt = "2026-12-19T00:00:00Z",
        mergedAt = if (state == PullRequestState.MERGED) "2026-12-19T00:00:00Z" else null,
        closedAt = if (state != PullRequestState.OPEN) "2026-12-19T00:00:00Z" else null,
        reviewers = emptyList(),
        labels = emptyList(),
        checks = emptyList(),
        mergeMethodsAllowed = mergeMethodsAllowed,
        headSha = "abc12345",
        viewer = "jun",
        autoMergeEnabled = autoMergeEnabled,
        autoMergeMethod = autoMergeMethod,
        workflowApprovalsRequired = workflowApprovalsRequired,
        maintainerCanModify = true,
    )

    @Test
    fun actionLabelsRespectPullRequestVsMergeRequestTerminology() {
        assertEquals("Merge pull request", PullRequestActionsLogic.actionLabel(PullRequestAction.MERGE, prTerm))
        assertEquals("Merge merge request", PullRequestActionsLogic.actionLabel(PullRequestAction.MERGE, mrTerm))
        assertEquals("Close pull request", PullRequestActionsLogic.actionLabel(PullRequestAction.CLOSE, prTerm))
        assertEquals("Close merge request", PullRequestActionsLogic.actionLabel(PullRequestAction.CLOSE, mrTerm))
        assertEquals("Reopen pull request", PullRequestActionsLogic.actionLabel(PullRequestAction.REOPEN, prTerm))
        assertEquals("Reopen merge request", PullRequestActionsLogic.actionLabel(PullRequestAction.REOPEN, mrTerm))
        assertEquals("Create revert pull request", PullRequestActionsLogic.actionLabel(PullRequestAction.REVERT, prTerm))
        assertEquals("Create revert merge request", PullRequestActionsLogic.actionLabel(PullRequestAction.REVERT, mrTerm))
        assertEquals("Mark ready for review", PullRequestActionsLogic.actionLabel(PullRequestAction.READY, prTerm))
        assertEquals("Convert to draft", PullRequestActionsLogic.actionLabel(PullRequestAction.DRAFT, prTerm))
        assertEquals("Delete branch", PullRequestActionsLogic.actionLabel(PullRequestAction.DELETE_BRANCH, prTerm))
    }

    @Test
    fun resolveMergeMethodPrefersSelectedThenProjectDefaultThenLastUsedThenSquash() {
        val pr = sampleDetail()
        assertEquals(
            PullRequestMergeMethod.REBASE,
            PullRequestActionsLogic.resolveMergeMethod(
                pr = pr,
                selected = PullRequestMergeMethod.REBASE,
                projectDefault = PullRequestMergeMethod.MERGE,
                lastUsed = PullRequestMergeMethod.SQUASH,
            ),
        )
        assertEquals(
            PullRequestMergeMethod.MERGE,
            PullRequestActionsLogic.resolveMergeMethod(
                pr = pr,
                selected = PullRequestMergeMethod.FAST_FORWARD,
                projectDefault = PullRequestMergeMethod.MERGE,
                lastUsed = PullRequestMergeMethod.SQUASH,
            ),
        )
        assertEquals(
            PullRequestMergeMethod.SQUASH,
            PullRequestActionsLogic.resolveMergeMethod(pr, null, null, null),
        )
        val mergeOnly = sampleDetail(mergeMethodsAllowed = setOf(PullRequestMergeMethod.MERGE))
        assertEquals(
            PullRequestMergeMethod.MERGE,
            PullRequestActionsLogic.resolveMergeMethod(mergeOnly, null, null, null),
        )
    }

    @Test
    fun canPerformActionEnforcesStateAndCapabilities() {
        val openPr = sampleDetail()
        assertTrue(PullRequestActionsLogic.canPerform(openPr, PullRequestAction.MERGE))
        assertTrue(PullRequestActionsLogic.canPerform(openPr, PullRequestAction.DRAFT))
        assertFalse(PullRequestActionsLogic.canPerform(openPr, PullRequestAction.READY))
        assertFalse(PullRequestActionsLogic.canPerform(openPr, PullRequestAction.DELETE_BRANCH))
        assertFalse(PullRequestActionsLogic.canPerform(openPr, PullRequestAction.REOPEN))
        assertFalse(PullRequestActionsLogic.canPerform(openPr, PullRequestAction.REVERT))
        assertFalse(PullRequestActionsLogic.canPerform(openPr, PullRequestAction.APPROVE_WORKFLOWS))

        val draftPr = sampleDetail(isDraft = true)
        assertTrue(PullRequestActionsLogic.canPerform(draftPr, PullRequestAction.READY))
        assertFalse(PullRequestActionsLogic.canPerform(draftPr, PullRequestAction.MERGE))
        assertFalse(PullRequestActionsLogic.canPerform(draftPr, PullRequestAction.ENABLE_AUTO_MERGE))

        val mergedPr = sampleDetail(state = PullRequestState.MERGED)
        assertTrue(PullRequestActionsLogic.canPerform(mergedPr, PullRequestAction.REVERT))
        assertTrue(PullRequestActionsLogic.canPerform(mergedPr, PullRequestAction.DELETE_BRANCH))
        assertFalse(PullRequestActionsLogic.canPerform(mergedPr, PullRequestAction.MERGE))

        val closedPr = sampleDetail(state = PullRequestState.CLOSED)
        assertTrue(PullRequestActionsLogic.canPerform(closedPr, PullRequestAction.REOPEN))
        assertTrue(PullRequestActionsLogic.canPerform(closedPr, PullRequestAction.DELETE_BRANCH))

        val workflowPr = sampleDetail(workflowApprovalsRequired = 2)
        assertTrue(PullRequestActionsLogic.canPerform(workflowPr, PullRequestAction.APPROVE_WORKFLOWS))
    }

    @Test
    fun mergeUnavailableReasonAndControlStatusMatchRnCopy() {
        val openPr = sampleDetail()
        assertNull(PullRequestActionsLogic.mergeUnavailableReason(openPr, true, prTerm))
        assertEquals(
            "This environment connection is read-only.",
            PullRequestActionsLogic.mergeUnavailableReason(openPr, false, prTerm),
        )

        val conflicting = sampleDetail(mergeability = PullRequestMergeability.CONFLICTING)
        assertEquals(
            "Resolve the branch conflicts before merging.",
            PullRequestActionsLogic.mergeUnavailableReason(conflicting, true, prTerm),
        )
        assertEquals(
            "Resolve conflicts to merge",
            PullRequestActionsLogic.mergeControlStatus(conflicting, false, false, false, prTerm)?.label,
        )

        val autoMerge = sampleDetail(autoMergeEnabled = true, autoMergeMethod = PullRequestMergeMethod.SQUASH)
        val autoStatus = PullRequestActionsLogic.mergeControlStatus(autoMerge, false, false, false, prTerm)
        assertEquals("Auto-merge pending (Squash)", autoStatus?.label)
        assertTrue(autoStatus?.autoMergePending == true)
        assertFalse(PullRequestActionsLogic.canExecuteImmediateMerge(autoMerge, true))

        val draftPr = sampleDetail(isDraft = true)
        val draftReady = PullRequestActionsLogic.mergeControlStatus(draftPr, true, false, false, prTerm)
        assertEquals("Mark ready for review", draftReady?.label)
        assertEquals(PullRequestAction.READY, draftReady?.action)
    }

    @Test
    fun providerLabelsAndChecksUrlsMatchForgeDefinitions() {
        assertEquals("Open on GitHub", PullRequestActionsLogic.openOnProviderLabel("github"))
        assertEquals("Open on GitLab", PullRequestActionsLogic.openOnProviderLabel("gitlab"))
        assertEquals("Open on source control", PullRequestActionsLogic.openOnProviderLabel("custom"))
        assertEquals(
            "https://github.com/goat-si/goat/pull/6537/checks",
            PullRequestActionsLogic.checksUrl("github", "https://github.com/goat-si/goat/pull/6537/"),
        )
        assertEquals(
            "https://gitlab.com/goat-si/goat/-/merge_requests/12",
            PullRequestActionsLogic.checksUrl("gitlab", "https://gitlab.com/goat-si/goat/-/merge_requests/12"),
        )
    }
}
