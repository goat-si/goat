package si.goat.mobile.navigation

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Route lookup, settings/overlay flags, and sheet detent deduplication. */
class GoatRouteTableTest {
    @Test
    fun namesAreTheRnRootRoutesWithoutRnMachinery() {
        // The 103 names of RN, plus the native-only 1Password accounts and Agent approvals pages.
        assertEquals(103 + 2, GoatRouteName.entries.size)
        assertNull(GoatRouteName.fromRnName("Home"))
        assertNull(GoatRouteName.fromRnName("NotFound"))
        assertNull(GoatRouteName.fromRnName("ComponentCatalog"))
        assertEquals(GoatRouteName.SettingsDecisionInbox, GoatRouteName.fromRnName("SettingsDecisionInbox"))
    }

    @Test
    fun settingsAndOverlayFlagsFollowRn() {
        assertTrue(GoatRouteName.SettingsAccount.isSettingsPage)
        assertTrue(GoatRouteName.Settings.isSettingsRoute)
        assertFalse(GoatRouteName.Settings.isSettingsPage)
        assertFalse(GoatRouteName.SettingsLegal.isSettingsRoute)
        // Listed overlays that are cards on Android still sit above the workspace.
        assertTrue(GoatRouteName.NewTaskProject.isWorkspaceOverlay)
        assertTrue(GoatRouteName.Connections.isWorkspaceOverlay)
        assertTrue(GoatRouteName.GitCommit.isWorkspaceOverlay)
        assertFalse(GoatRouteName.Thread.isWorkspaceOverlay)
        assertFalse(GoatRouteName.PullRequests.isWorkspaceOverlay)
        assertNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironmentDetail))
        assertNull(GoatRoute.settingsPageRoute(GoatRouteName.Settings))
        assertEquals(GoatRouteName.SettingsUsage, GoatRoute.settingsPageRoute(GoatRouteName.SettingsUsage)?.name)
    }

    @Test
    fun sheetDetentsAreDeduplicatedForAnchors() {
        assertEquals(listOf(0.92f), detentFractions(GoatRouteName.NoteStartWork.let { (it.presentation as GoatRoutePresentation.FormSheet).detents }))
        assertEquals(listOf(0.55f, 0.7f), detentFractions((GoatRouteName.Pair.presentation as GoatRoutePresentation.FormSheet).detents))
        assertEquals(emptyList<Float>(), detentFractions(listOf(GoatSheetDetent.FitToContents)))
    }
}
