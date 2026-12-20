package si.goat.mobile.ui.adaptive

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatStackEntry
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.features.adaptive.RailDestination
import si.goat.mobile.features.adaptive.androidFallbackBackTab
import si.goat.mobile.features.adaptive.isListPinned
import si.goat.mobile.features.adaptive.isWorkspacePage
import si.goat.mobile.features.adaptive.projectSplitStack
import si.goat.mobile.features.adaptive.resetToRailDestination
import si.goat.mobile.features.adaptive.selectedRailDestination
import si.goat.mobile.features.adaptive.splitBackPopCount

/** Pass-2 U6-08, U6-11, U6-12, U6-13; RN createWorkspaceStackNavigator.android.tsx and android-workspace-navigation.ts. */
class AdaptiveSplitStackTest {
    private val ref = GoatThreadRef("env-1", "thread-1")
    private val thread = GoatRoute.Thread(GoatThreadTarget.Existing(ref))

    private fun entries(vararg routes: GoatRoute) = routes.mapIndexed { index, route -> GoatStackEntry(index + 1L, route) }

    private fun navigator(): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            GoatRouteName.entries.forEach { name -> register(name) {} }
        }
        return GoatNavigator(GoatNavigationState(), registry)
    }

    @Test
    fun cardRoutesStayInTheDetailColumnUntilTheFirstSheetOrModal() {
        val files = GoatRoute.ThreadTerminal(ref)
        val queue = GoatRoute.ThreadQueue(ref)
        val projection = projectSplitStack(entries(thread, files, queue, GoatRoute.PullRequests))
        assertEquals(listOf(thread, files), projection.detail.map { it.route })
        assertEquals(listOf(queue, GoatRoute.PullRequests), projection.overlays.map { it.route })
        assertTrue(projectSplitStack(emptyList()).detail.isEmpty())
    }

    @Test
    fun backFromAThreadSkipsCopiesOfTheSameThread() {
        assertEquals(0, splitBackPopCount(emptyList()))
        assertEquals(1, splitBackPopCount(entries(thread)))
        assertEquals(2, splitBackPopCount(entries(GoatRoute.PullRequests, thread, thread)))
        val other = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "thread-2")))
        assertEquals(1, splitBackPopCount(entries(other, thread)))
        assertEquals(1, splitBackPopCount(entries(thread, GoatRoute.ThreadTerminal(ref))))
    }

    @Test
    fun backAtHomeReturnsToBotsFromAnotherTab() {
        val all = WorkspaceTab.FIXED_ORDER
        assertEquals(WorkspaceTab.BOTS, androidFallbackBackTab(all, WorkspaceTab.LIBRARY))
        assertNull(androidFallbackBackTab(all, WorkspaceTab.BOTS))
        assertEquals(WorkspaceTab.THREADS, androidFallbackBackTab(listOf(WorkspaceTab.THREADS, WorkspaceTab.INBOX), WorkspaceTab.INBOX))
    }

    @Test
    fun theListIsPinnedAtHomeAndOnTheBareSettingsList() {
        assertTrue(isListPinned(emptyList()))
        assertTrue(isListPinned(entries(GoatRoute.Settings)))
        assertFalse(isListPinned(entries(thread)))
        assertFalse(isListPinned(entries(GoatRoute.Settings, GoatRoute.SettingsLegal)))
    }

    @Test
    fun railSelectionResetsTheWholeStackEvenOnTheSameTab() {
        val nav = navigator()
        nav.selectDetail(thread)
        nav.navigate(GoatRoute.ThreadQueue(ref))
        assertEquals(WorkspaceTab.THREADS, nav.selectedTab)
        nav.resetToRailDestination(RailDestination.Tab(WorkspaceTab.THREADS))
        assertTrue(nav.stack.isEmpty())
        assertEquals(WorkspaceTab.THREADS, nav.selectedTab)

        nav.selectDetail(thread)
        nav.resetToRailDestination(RailDestination.Tab(WorkspaceTab.INBOX))
        assertTrue(nav.stack.isEmpty())
        assertEquals(WorkspaceTab.INBOX, nav.selectedTab)
        assertTrue(isWorkspacePage(nav))
    }

    @Test
    fun railSettingsOpensTheSettingsListAloneAndIsAWorkspacePage() {
        val nav = navigator()
        nav.selectDetail(thread)
        nav.resetToRailDestination(RailDestination.Settings)
        assertEquals(listOf<GoatRoute>(GoatRoute.Settings), nav.stack.map { it.route })
        assertEquals(RailDestination.Settings, selectedRailDestination(nav))
        assertTrue(isWorkspacePage(nav))
        nav.resetToRailDestination(RailDestination.Tab(WorkspaceTab.THREADS))
        assertEquals(RailDestination.Tab(WorkspaceTab.THREADS), selectedRailDestination(nav))
        assertFalse(isWorkspacePage(nav))
    }
}
