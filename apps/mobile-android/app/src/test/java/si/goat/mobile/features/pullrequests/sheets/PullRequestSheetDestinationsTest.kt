package si.goat.mobile.features.pullrequests.sheets

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.prs.data.PendingReviewComment
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.features.prs.sheets.pendingCommentRoute

class PullRequestSheetDestinationsTest {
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
