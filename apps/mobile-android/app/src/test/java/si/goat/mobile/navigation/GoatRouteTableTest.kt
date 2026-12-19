package si.goat.mobile.navigation

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** RN's Android presentation of each root route (Stack.tsx, Android branch of every platform switch). */
class GoatRouteTableTest {
    private fun sheet(vararg fractions: Float) =
        GoatRoutePresentation.FormSheet(fractions.map { GoatSheetDetent.Fraction(it) }, grabberVisible = true)

    @Test
    fun androidPresentationsMatchStackTsx() {
        val expected = mapOf(
            GoatRouteName.NoteStartWork to sheet(0.92f, 0.92f),
            GoatRouteName.PullRequestFiles to sheet(0.6f, 0.92f),
            GoatRouteName.PullRequestReviewers to sheet(0.75f, 0.92f),
            GoatRouteName.PullRequestReview to sheet(0.75f, 0.92f),
            GoatRouteName.PullRequestEdit to sheet(0.75f, 0.92f),
            GoatRouteName.ThreadQueue to sheet(0.65f, 0.95f),
            GoatRouteName.ThreadBackgroundWork to sheet(0.5f, 0.9f),
            GoatRouteName.ThreadAgents to sheet(0.5f, 0.9f),
            GoatRouteName.GitOverview to sheet(0.55f, 0.92f),
            GoatRouteName.ThreadPullRequests to sheet(0.55f, 0.92f),
            GoatRouteName.GitBranches to sheet(0.55f, 0.92f),
            GoatRouteName.GitCommit to sheet(0.8f, 0.92f),
            // RN Android GitConfirmSheet.tsx:138-145 overrides Stack.tsx:1057 with fitToContents (pass 7 N8-306).
            GoatRouteName.GitConfirm to GoatRoutePresentation.FormSheet(listOf(GoatSheetDetent.FitToContents), grabberVisible = true),
            GoatRouteName.Pair to sheet(0.55f, 0.7f),
            GoatRouteName.ConnectionsNew to sheet(0.55f, 0.92f),
            GoatRouteName.NewTaskThreadSettings to
                GoatRoutePresentation.FormSheet(listOf(GoatSheetDetent.FitToContents), grabberVisible = true),
            GoatRouteName.ThreadSettingsSheet to
                GoatRoutePresentation.FormSheet(listOf(GoatSheetDetent.FitToContents), grabberVisible = true),
            GoatRouteName.PullRequestInlineComment to GoatRoutePresentation.FullScreenModal,
            GoatRouteName.ThreadReviewComment to GoatRoutePresentation.FullScreenModal,
            GoatRouteName.ThreadInspectorFullscreen to GoatRoutePresentation.FullScreenModal,
            GoatRouteName.ThreadDevicePreview to GoatRoutePresentation.FullScreenModal,
            GoatRouteName.ThreadBrowserPreview to GoatRoutePresentation.FullScreenModal,
            GoatRouteName.ThreadMcpApp to GoatRoutePresentation.FullScreenModal,
            GoatRouteName.SettingsLegal to GoatRoutePresentation.FullScreenModal,
            GoatRouteName.Settings to GoatRoutePresentation.Card(animated = false),
            // Android pushes these as cards where iOS uses sheets.
            GoatRouteName.PullRequestLabels to GoatRoutePresentation.Card(),
            GoatRouteName.PullRequestFilterSearch to GoatRoutePresentation.Card(),
            GoatRouteName.NewTaskModelPicker to GoatRoutePresentation.Card(),
            GoatRouteName.ThreadModelPicker to GoatRoutePresentation.Card(),
            GoatRouteName.SettingsScheduledTaskModel to GoatRoutePresentation.Card(),
            GoatRouteName.Connections to GoatRoutePresentation.Card(),
        )
        for (name in GoatRouteName.entries) {
            assertEquals(name.rnName, expected[name] ?: GoatRoutePresentation.Card(), name.presentation)
        }
        assertTrue(GoatRouteName.entries.filter { it.presentation is GoatRoutePresentation.FormSheet }
            .all { (it.presentation as GoatRoutePresentation.FormSheet).cornerRadiusDp == 28 })
    }

    @Test
    fun namesAreTheRnRootRoutesWithoutRnMachinery() {
        assertEquals(100, GoatRouteName.entries.size)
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
    fun titlesAndLinkPathsFollowRn() {
        assertEquals("GOAT Bot", GoatRouteName.GoatBot.title)
        assertEquals("Decision inbox", GoatRouteName.SettingsDecisionInbox.title)
        assertEquals("Add Environment", GoatRouteName.SettingsEnvironmentNew.title)
        assertEquals("threads/:environmentId/:threadId/git/commit", GoatRouteName.GitCommit.linkingPath)
        assertEquals("settings/hub-devices", GoatRouteName.SettingsHubNodes.linkingPath)
        assertEquals(listOf("new/draft"), GoatRouteName.Thread.linkingAliases)
    }

    @Test
    fun sheetDetentsAreDeduplicatedForAnchors() {
        assertEquals(listOf(0.92f), detentFractions(GoatRouteName.NoteStartWork.let { (it.presentation as GoatRoutePresentation.FormSheet).detents }))
        assertEquals(listOf(0.55f, 0.7f), detentFractions((GoatRouteName.Pair.presentation as GoatRoutePresentation.FormSheet).detents))
        assertEquals(emptyList<Float>(), detentFractions(listOf(GoatSheetDetent.FitToContents)))
    }
}
