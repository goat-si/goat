package si.goat.mobile.features.git

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/**
 * Pass 9 N10-101: a pull request opened from the Git overview sheet replaces the sheet, so Back returns to the
 * thread (RN GitOverviewSheet.tsx:118-121 useOpenPullRequest({ replace: presentation === "sheet" }),
 * native/useOpenPullRequest.ts:40-41). Elsewhere (the thread's git toast) it is pushed.
 */
class GitPullRequestNavigationTest {
    private val ref = GoatThreadRef("env-1", "thread-1")
    private val pr = GoatRoute.PullRequest("env-1", "proj-1", "goat-si/goat", 42)

    private fun navigator(): GoatNavigator {
        val registry = GoatDestinationRegistry()
        GoatRouteName.entries.forEach { registry.register(it) { } }
        return GoatNavigator(state = GoatNavigationState(), registry = registry)
    }

    @Test
    fun fromTheGitOverviewSheetThePullRequestReplacesTheSheet() {
        val nav = navigator()
        nav.navigate(GoatRoute.Thread(GoatThreadTarget.Existing(ref)))
        nav.push(GoatRoute.GitOverview(ref))
        nav.openPullRequestRoute(pr)
        assertEquals(listOf(GoatRouteName.Thread, GoatRouteName.PullRequest), nav.stack.map { it.route.name })
    }

    @Test
    fun fromTheThreadThePullRequestIsPushed() {
        val nav = navigator()
        nav.navigate(GoatRoute.Thread(GoatThreadTarget.Existing(ref)))
        nav.openPullRequestRoute(pr)
        assertEquals(listOf(GoatRouteName.Thread, GoatRouteName.PullRequest), nav.stack.map { it.route.name })
        nav.goBack()
        assertEquals(listOf(GoatRouteName.Thread), nav.stack.map { it.route.name })
    }
}
