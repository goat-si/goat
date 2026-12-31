package si.goat.mobile.navigation

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** RN's Android root-stack rules, one behavior per test (citations in GoatNavigator.kt). */
class GoatNavigatorTest {
    private val unregistered = mutableListOf<GoatRoute>()
    private var keyboardDismissals = 0

    private fun navigator(vararg missing: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry()
        GoatRouteName.entries.filter { it !in missing }.forEach { registry.register(it) { } }
        return GoatNavigator(
            state = GoatNavigationState(),
            registry = registry,
            effects = GoatNavigatorEffects(dismissKeyboard = { keyboardDismissals += 1 }),
            onUnregisteredRoute = { unregistered += it },
        )
    }

    private fun thread(id: String, environment: String = "env-1") =
        GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(environment, id)))

    private fun GoatNavigator.names() = stack.map { it.route.name }

    @Test
    fun coldStartIsBotsWithNothingAbove() {
        val nav = navigator()
        assertEquals(WorkspaceTab.BOTS, nav.selectedTab)
        assertTrue(nav.stack.isEmpty())
        assertFalse(nav.goBack())
    }

    @Test
    fun navigateUpdatesTheFocusedSameNameRouteAndPushesOtherNames() {
        val nav = navigator()
        nav.navigate(GoatRoute.PullRequests)
        val file = GoatFilesScope("env-1", "t1")
        nav.navigate(GoatRoute.ThreadFile(file, listOf("a.kt")))
        val key = nav.stack.last().key
        nav.navigate(GoatRoute.ThreadFile(file, listOf("b.kt")))
        assertEquals(listOf(GoatRouteName.PullRequests, GoatRouteName.ThreadFile), nav.names())
        assertEquals(key, nav.stack.last().key)
        assertEquals(listOf("b.kt"), (nav.topRoute as GoatRoute.ThreadFile).path)
    }

    @Test
    fun pushKeepsTheSameNameRouteBelowForBack() {
        val nav = navigator()
        val file = GoatFilesScope("env-1", "t1")
        nav.navigate(GoatRoute.ThreadFile(file, listOf("a.kt")))
        nav.push(GoatRoute.ThreadFile(file, listOf("b.kt")))
        nav.push(GoatRoute.ThreadFile(file, listOf("b.kt")))
        assertEquals(2, nav.stack.size)
        nav.goBack()
        assertEquals(listOf("a.kt"), (nav.topRoute as GoatRoute.ThreadFile).path)
    }

    @Test
    fun replaceSwapsTheTopRoute() {
        val nav = navigator()
        nav.navigate(GoatRoute.PullRequests)
        nav.navigate(GoatRoute.ThreadFiles(GoatFilesScope("env-1", "t1")))
        nav.replace(GoatRoute.ThreadFile(GoatFilesScope("env-1", "t1"), listOf("x")))
        assertEquals(listOf(GoatRouteName.PullRequests, GoatRouteName.ThreadFile), nav.names())
    }

    @Test
    fun selectDetailMakesTheDetailTheOnlyPageAndSelectsItsList() {
        val nav = navigator()
        nav.navigate(GoatRoute.PullRequests)
        nav.selectDetail(GoatRoute.GoatBot())
        assertEquals(listOf(GoatRouteName.GoatBot), nav.names())
        assertEquals(WorkspaceTab.BOTS, nav.selectedTab)
        nav.selectDetail(thread("t1"))
        assertEquals(WorkspaceTab.THREADS, nav.selectedTab)
        assertTrue(keyboardDismissals >= 2)
    }

    @Test
    fun selectDetailReusesTheSameDetailAndTheCurrentPageOfTheSameKind() {
        val nav = navigator()
        nav.selectDetail(thread("t1"))
        val key = nav.stack.single().key
        nav.navigate(GoatRoute.GitOverview(GoatThreadRef("env-1", "t1")))
        nav.selectDetail(thread("t1"))
        assertEquals(key, nav.stack.single().key)
        // Another thread reuses the current Thread page (the column updates in place).
        nav.selectDetail(thread("t2"))
        assertEquals(key, nav.stack.single().key)
        assertEquals("t2", nav.topRoute?.threadRef?.threadId)
        // A different kind gets a new entry.
        nav.selectDetail(GoatRoute.GoatBot())
        assertNotEquals(key, nav.stack.single().key)
    }

    @Test
    fun selectDetailCanOpenTheReviewersSheetInTheSameStep() {
        val nav = navigator()
        val pr = GoatRoute.PullRequest("env-1", "p1", "goat/goat", 7)
        nav.selectDetail(pr, sheet = GoatRoute.PullRequestReviewers())
        assertEquals(listOf(GoatRouteName.PullRequest, GoatRouteName.PullRequestReviewers), nav.names())
    }

    @Test
    fun openSettingsPutsThePageAboveTheListAndKeepsTheirEntries() {
        val nav = navigator()
        nav.selectDetail(thread("t1"))
        val usage = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsUsage))
        nav.openSettings(usage)
        assertEquals(listOf(GoatRouteName.Settings, GoatRouteName.SettingsUsage), nav.names())
        assertTrue(nav.isSettingsOpen)
        val keys = nav.stack.map { it.key }
        nav.openSettings(usage)
        assertEquals(keys, nav.stack.map { it.key })
        nav.openSettings(checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsAccount)))
        assertEquals(keys.first(), nav.stack.first().key)
        assertNotEquals(keys.last(), nav.stack.last().key)
        nav.goBack()
        assertEquals(listOf(GoatRouteName.Settings), nav.names())
        assertTrue(nav.isSettingsOpen)
        nav.goBack()
        assertTrue(nav.stack.isEmpty())
    }

    @Test
    fun settingsIsOpenOnlyWhileASettingsRouteIsTheTopWorkspaceRoute() {
        val nav = navigator()
        // A Settings page pushed without the list stays a detail of the current tab.
        nav.navigate(checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsUsageAccount)))
        assertFalse(nav.isSettingsOpen)
        nav.popToWorkspace()
        nav.navigate(GoatRoute.Settings)
        assertTrue(nav.isSettingsOpen)
        // A sheet over Settings does not close it.
        nav.navigate(GoatRoute.ConnectionsNew())
        assertTrue(nav.isSettingsOpen)
        // A thread pushed above Settings does.
        nav.push(thread("t1"))
        assertFalse(nav.isSettingsOpen)
    }

    @Test
    fun selectTabDropsPagesButKeepsEverythingFromTheFirstOverlayUp() {
        val nav = navigator()
        nav.selectDetail(thread("t1"))
        nav.navigate(GoatRoute.GitOverview(GoatThreadRef("env-1", "t1")))
        nav.navigate(GoatRoute.ThreadFiles(GoatFilesScope("env-1", "t1")))
        assertTrue(nav.selectTab(WorkspaceTab.INBOX))
        assertEquals(listOf(GoatRouteName.GitOverview, GoatRouteName.ThreadFiles), nav.names())
        assertEquals(WorkspaceTab.INBOX, nav.selectedTab)
    }

    @Test
    fun selectingTheSameTabReportsAChangeOnlyWhenThePageCloses() {
        val nav = navigator()
        nav.selectTab(WorkspaceTab.THREADS)
        assertFalse(nav.selectTab(WorkspaceTab.THREADS))
        nav.selectDetail(thread("t1"))
        assertTrue(nav.selectTab(WorkspaceTab.THREADS))
        assertTrue(nav.stack.isEmpty())
    }

    @Test
    fun selectSettingsTabShowsTheListAndKeepsOverlays() {
        val nav = navigator()
        nav.selectDetail(thread("t1"))
        nav.navigate(GoatRoute.ThreadQueue(GoatThreadRef("env-1", "t1")))
        nav.selectSettingsTab()
        assertEquals(listOf(GoatRouteName.Settings, GoatRouteName.ThreadQueue), nav.names())
    }

    @Test
    fun goBackPopsOneLevelAndDismissPresentationClosesTheTopSheetWithItsPushes() {
        val nav = navigator()
        nav.navigate(GoatRoute.PullRequests)
        nav.navigate(GoatRoute.GitOverview(GoatThreadRef("env-1", "t1")))
        nav.navigate(GoatRoute.GitCommit(GoatThreadRef("env-1", "t1")))
        nav.push(GoatRoute.ThreadFiles(GoatFilesScope("env-1", "t1")))
        assertTrue(nav.goBack())
        assertEquals(GoatRouteName.GitCommit, nav.topRoute?.name)
        assertTrue(nav.dismissPresentation())
        assertEquals(listOf(GoatRouteName.PullRequests, GoatRouteName.GitOverview), nav.names())
        nav.dismissEntry(nav.stack.last().key)
        assertEquals(listOf(GoatRouteName.PullRequests), nav.names())
        assertFalse(nav.dismissPresentation())
    }

    @Test
    fun anUnregisteredRouteOpensNothingAndIsReported() {
        val nav = navigator(GoatRouteName.SettingsUsage, GoatRouteName.Settings)
        val usage = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsUsage))
        assertFalse(nav.canOpen(GoatRouteName.SettingsUsage))
        assertFalse(nav.navigate(usage))
        assertFalse(nav.openSettings(checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsAccount))))
        assertFalse(nav.selectSettingsTab())
        assertTrue(nav.stack.isEmpty())
        assertEquals(listOf(GoatRouteName.SettingsUsage, GoatRouteName.Settings, GoatRouteName.Settings), unregistered.map { it.name })
    }

    @Test
    fun aPartialRegistrationRefusesTheParamsItDoesNotDraw() {
        val registry = GoatDestinationRegistry()
        registry.registerPartial(GoatRouteName.Thread, { (it as GoatRoute.Thread).target is GoatThreadTarget.Existing }) { }
        val nav = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = { unregistered += it })
        assertFalse(nav.selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft()))))
        assertTrue(nav.selectDetail(thread("t1")))
        assertEquals(1, unregistered.size)
    }

    @Test
    fun entriesThatLeaveTheStackLoseTheirViewModels() {
        val nav = navigator()
        nav.navigate(GoatRoute.PullRequests)
        val key = nav.stack.single().key
        val store = nav.state.viewModelStore(key)
        assertTrue(store === nav.state.viewModelStore(key))
        nav.goBack()
        assertTrue(store !== nav.state.viewModelStore(key))
    }
}
