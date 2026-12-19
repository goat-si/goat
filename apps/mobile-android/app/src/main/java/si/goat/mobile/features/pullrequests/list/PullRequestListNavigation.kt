package si.goat.mobile.features.pullrequests.list

import si.goat.mobile.features.pullrequests.data.PullRequestRoutes
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.navigation.GoatNavigator

/**
 * Where a pull request opens from the list (RN `PullRequestsScreen.tsx:129-133` and the Android branch of
 * `usePullRequestListActions.ts:86-96`). A pushed list (the card opened from Library or the account menu) pushes
 * the pull request above itself, so Back returns to the list. Only the list embedded as a workspace page selects
 * the pull request as the workspace detail.
 */
internal object PullRequestListNavigation {
    fun open(navigator: GoatNavigator, target: PullRequestTarget, pushed: Boolean, inSplitView: Boolean) {
        val route = PullRequestRoutes.pullRequest(target)
        if (!navigator.canDraw(route)) return
        if (selectsDetail(pushed, inSplitView)) navigator.selectDetail(route) else navigator.push(route)
    }

    fun requestReview(navigator: GoatNavigator, target: PullRequestTarget, pushed: Boolean, inSplitView: Boolean) {
        val prRoute = PullRequestRoutes.pullRequest(target)
        val reviewersRoute = PullRequestRoutes.reviewers(target)
        if (selectsDetail(pushed, inSplitView) && navigator.canDraw(prRoute) && navigator.canDraw(reviewersRoute)) {
            navigator.selectDetail(prRoute, sheet = reviewersRoute)
        } else {
            if (navigator.canDraw(prRoute)) navigator.push(prRoute)
            if (navigator.canDraw(reviewersRoute)) navigator.navigate(reviewersRoute)
        }
    }

    private fun selectsDetail(pushed: Boolean, inSplitView: Boolean): Boolean = !pushed && inSplitView
}
