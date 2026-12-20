package si.goat.mobile.features.pullrequests.list

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.features.prs.list.PullRequestListNavigation

/** N7-301: a pushed pull request list keeps its place on the stack on wide screens too. */
class PullRequestListNavigationTest {
    private val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)

    private fun navigator(): GoatNavigator {
        val registry = GoatDestinationRegistry()
        GoatRouteName.entries.forEach { registry.register(it) { } }
        return GoatNavigator(GoatNavigationState(), registry)
    }

    private fun GoatNavigator.names() = stack.map { it.route.name }

    @Test
    fun pushedListPushesThePullRequestInSplitView() {
        val nav = navigator()
        nav.selectTab(WorkspaceTab.LIBRARY)
        nav.push(GoatRoute.PullRequests)
        PullRequestListNavigation.open(nav, target, pushed = true, inSplitView = true)
        assertEquals(listOf(GoatRouteName.PullRequests, GoatRouteName.PullRequest), nav.names())
        assertEquals(WorkspaceTab.LIBRARY, nav.selectedTab)
        nav.goBack()
        assertEquals(listOf(GoatRouteName.PullRequests), nav.names())
    }

    @Test
    fun pushedListRequestReviewPushesThePullRequestAndOpensReviewersInSplitView() {
        val nav = navigator()
        nav.push(GoatRoute.PullRequests)
        PullRequestListNavigation.requestReview(nav, target, pushed = true, inSplitView = true)
        assertEquals(
            listOf(GoatRouteName.PullRequests, GoatRouteName.PullRequest, GoatRouteName.PullRequestReviewers),
            nav.names(),
        )
    }

    @Test
    fun embeddedListSelectsTheDetailInSplitView() {
        val nav = navigator()
        PullRequestListNavigation.open(nav, target, pushed = false, inSplitView = true)
        assertEquals(listOf(GoatRouteName.PullRequest), nav.names())
        PullRequestListNavigation.requestReview(nav, target, pushed = false, inSplitView = true)
        assertEquals(listOf(GoatRouteName.PullRequest, GoatRouteName.PullRequestReviewers), nav.names())
    }

    @Test
    fun pushedListPushesOnCompactScreens() {
        val nav = navigator()
        nav.push(GoatRoute.PullRequests)
        PullRequestListNavigation.open(nav, target, pushed = true, inSplitView = false)
        assertEquals(listOf(GoatRouteName.PullRequests, GoatRouteName.PullRequest), nav.names())
    }
}
