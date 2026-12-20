package si.goat.mobile.features.pullrequests.sheets

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.prs.data.PendingReviewComment
import si.goat.mobile.features.prs.data.PullRequestEditField
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.data.PullRequestReviewMode
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.features.prs.sheets.pendingCommentRoute
import si.goat.mobile.features.prs.sheets.registerPullRequestSheetDestinations

class PullRequestSheetDestinationsTest {

    @Test
    fun registersAllFiveSheetRoutes() {
        val registry = GoatDestinationRegistry()
        val client = previewClientWithOfflineMachine()
        val drafts = PullRequestReviewDraftStore()
        registry.registerPullRequestSheetDestinations(client, drafts)

        val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
        assertTrue(registry.isRegistered(GoatRouteName.PullRequestReview))
        assertTrue(registry.isRegistered(GoatRouteName.PullRequestEdit))
        assertTrue(registry.isRegistered(GoatRouteName.PullRequestReviewers))
        assertTrue(registry.isRegistered(GoatRouteName.PullRequestLabels))
        assertTrue(registry.isRegistered(GoatRouteName.PullRequestInlineComment))

        assertTrue(registry.canDraw(PullRequestRoutes.review(target, PullRequestReviewMode.REVIEW)))
        assertTrue(registry.canDraw(PullRequestRoutes.edit(target, PullRequestEditField.TITLE)))
        assertTrue(registry.canDraw(PullRequestRoutes.reviewers(target)))
        assertTrue(registry.canDraw(PullRequestRoutes.labels(target)))
        assertTrue(
            registry.canDraw(
                PullRequestRoutes.inlineComment(
                    target = target,
                    path = "ReviewWordDiff.kt",
                    position = PullRequestReviewPosition.Added(12),
                    headSha = "a66bf5f200006537",
                    code = "+val tokens = tokenize(new)",
                ),
            ),
        )
    }

    @Test
    fun pendingCommentRouteTargetsFileWhenOutdatedAndInlineCommentWhenCurrent() {
        val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
        val draft = PendingReviewComment(
            id = "draft-99",
            path = "src/ReviewWordDiff.kt",
            position = PullRequestReviewPosition.Added(12),
            body = "Check edge case",
            headSha = "sha-old",
            code = "+val x = 1",
        )

        val outdatedRoute = pendingCommentRoute(target, draft, outdated = true) as GoatRoute.PullRequestFile
        assertEquals("src/ReviewWordDiff.kt", PullRequestRoutes.path(outdatedRoute.params))
        assertEquals("draft-99", PullRequestRoutes.draftId(outdatedRoute.params))

        val currentRoute = pendingCommentRoute(target, draft, outdated = false) as GoatRoute.PullRequestInlineComment
        assertEquals("draft-99", PullRequestRoutes.draftId(currentRoute.params))
        assertEquals("sha-old", PullRequestRoutes.headSha(currentRoute.params))
    }
}
