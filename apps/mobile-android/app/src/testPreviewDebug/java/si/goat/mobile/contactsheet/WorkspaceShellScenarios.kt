package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.pm.ActivityInfo
import android.net.Uri
import android.view.View
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.lifecycle.ViewModelProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.robolectric.android.controller.ActivityController
import si.goat.mobile.MainActivity
import si.goat.mobile.ui.features.threads.ThreadStatusFilter
import si.goat.mobile.ui.workspace.WorkspaceTabViewModelsHolder

/**
 * The phone shell in the running app (debug demo launch), per RN Android: launch tab, Back, the account menu,
 * links, recreation, tab retention and the portrait lock. Called from WorkspaceNavigationRobolectricTest's one
 * test method (one Robolectric sandbox per Compose test class).
 */
internal class WorkspaceShellScenarios(
    private val ui: ComposeWindowDriver,
    private val launch: (String?) -> ActivityController<MainActivity>,
    private val removeWindowsExcept: (View?) -> Unit,
) {
    fun runAll() {
        launchOpensBotsAndBackReturnsToBotsBeforeLeaving()
        accountMenuShowsRegisteredRowsAndClosesWhenARowOpens()
        linksSelectTabsOpenThreadsAndAreNotReplayedOnRecreation()
        threadsFilterAndActionsSurviveRecreation()
        aVisitedTabKeepsItsScrollPosition()
        phonesRequestPortrait()
        newThreadAndTheMachinePillGoThroughTheNavigator()
        unregisteredDestinationsHaveNoControlsAndHiddenTabsShowNoSheets()
        libraryPairAnotherMachineAddsAServerAndTheTabPairButtonsChangeTheMachine()
        theUsageWidgetLinkOpensUsageOnLimitsColdAndWarm()
        backClearsTheThreadsSearchBeforeReturningToBots()
        theLastListItemClearsTheFloatingDock()
        artifactNoticesShowOverTheWorkspace()
        anUnsentDraftSurvivesRecreation()
        ShellEvidenceCaptures(ui, launch, removeWindowsExcept).captureAll()
    }

    private fun close(controller: ActivityController<MainActivity>) {
        controller.pause().stop().destroy()
        removeWindowsExcept(null)
    }

    private fun back(controller: ActivityController<MainActivity>) {
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
    }

    private fun launchOpensBotsAndBackReturnsToBotsBeforeLeaving() {
        val controller = launch(null)
        // RN starts on Bots (workspace-tabs-state.ts:51).
        ui.assertShows("Android Release Bot")
        ui.click("Library")
        ui.assertShows("Workspace library")
        back(controller)
        ui.assertShows("Android Release Bot")
        assertFalse(controller.get().isFinishing)
        // On Bots nothing handles Back, so the system leaves the app.
        assertFalse(controller.get().onBackPressedDispatcher.hasEnabledCallbacks())
        close(controller)
    }

    private fun accountMenuShowsRegisteredRowsAndClosesWhenARowOpens() {
        val controller = launch(null)
        // The avatar opens RN's account menu (AccountMenuPopover.tsx:109-355), not Add Environment, which the
        // trunk's avatar opened straight away.
        ui.click("Account menu")
        ui.assertShows("GOAT")
        assertFalse(ui.isShowing("Change machine"))
        ui.assertShows("paired hosts online")
        ui.assertShows("Pull requests")
        // A tap on the card's header keeps the menu open (pass-13 N14-304).
        ui.tapAt("GOAT")
        ui.assertShows("paired hosts online")
        // The open menu is modal: nothing under it is reachable (pass-6 N7-504).
        assertFalse(ui.describeClickables().contains("Quick prompt"))
        // Settings (lane 12F2), Pair a machine (lane A5) and Usage (lane A13) are registered; their rows show.
        assertTrue(ui.describeClickables().contains("Settings"))
        assertTrue(ui.describeClickables().contains("Pair a machine"))
        assertTrue(ui.describeClickables().contains("Usage"))
        // Usage opens over the Settings list (openSettings, AccountMenuPopover.tsx:326): Back returns to Settings.
        ui.click("Usage")
        val stack = ViewModelProvider(controller.get())[si.goat.mobile.navigation.GoatShellViewModel::class.java].navigation.stack
        assertEquals(
            listOf(si.goat.mobile.navigation.GoatRouteName.Settings, si.goat.mobile.navigation.GoatRouteName.SettingsUsage),
            stack.map { it.route.name },
        )
        back(controller)
        ui.assertShows("Search settings")
        back(controller)
        ui.click("Account menu")
        back(controller)
        assertFalse(ui.describeClickables().contains("Close account menu"))
        ui.click("Account menu")
        ui.click("Pull requests")
        ui.assertShows("All PRs")
        back(controller)
        ui.assertShows("Android Release Bot")
        assertFalse(ui.describeClickables().contains("Close account menu"))
        close(controller)
    }

    private fun linksSelectTabsOpenThreadsAndAreNotReplayedOnRecreation() {
        val controller = launch("goat2-preview://inbox")
        ui.assertShows("Approve preview release build check")
        controller.newIntent(Intent(Intent.ACTION_VIEW, Uri.parse("goat2-preview://threads/env-office/thread-m3b")))
        ui.settle()
        ui.assertShows("Open Files")
        // A warm tab link resets to Home on that tab (appLinking.ts:100-119).
        controller.newIntent(Intent(Intent.ACTION_VIEW, Uri.parse("goat2-dev://library")))
        ui.settle()
        ui.assertShows("Workspace library")
        // An incomplete thread link lands on Threads (appLinking.ts:71-75).
        controller.newIntent(Intent(Intent.ACTION_VIEW, Uri.parse("goat2://threads/env-office")))
        ui.settle()
        ui.assertShows("Load older threads")
        close(controller)

        val linked = launch("goat2-preview://threads/env-office/thread-m3b")
        ui.assertShows("Open Files")
        back(linked)
        ui.assertShows("Load older threads")
        // Recreation keeps the process: the launch link is not opened again.
        linked.recreate()
        removeWindowsExcept(linked.get().window.decorView)
        ui.settle()
        ui.assertShows("Load older threads")
        assertFalse(ui.describeClickables().contains("Open Files"))
        close(linked)
    }

    private fun threadsFilterAndActionsSurviveRecreation() {
        val controller = launch(null)
        ui.click("Threads")
        ui.click("Needs you")
        controller.recreate()
        removeWindowsExcept(controller.get().window.decorView)
        ui.settle()
        val holder = ViewModelProvider(controller.get())[WorkspaceTabViewModelsHolder::class.java]
        assertEquals(ThreadStatusFilter.NEEDS_ATTENTION, holder.models(controller.get().activeCoreClient, appCutover(controller), true).threads.uiState.value.statusFilter)
        // A row tapped after recreation reaches the new activity's navigator.
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Open Files")
        close(controller)
    }

    private fun appCutover(controller: ActivityController<MainActivity>) =
        (controller.get().application as si.goat.mobile.GoatNativeApplication).cutoverMigrationState

    private fun aVisitedTabKeepsItsScrollPosition() {
        val controller = launch(null)
        // Library is the demo tab whose content is taller than the window.
        ui.click("Library")
        val before = scrollTabList(by = 400f)
        assertTrue("the Library list scrolled", before > 0f)
        // The hidden Bots pane (visited at launch) is silent to accessibility while Library shows.
        assertFalse(ui.describeClickables().contains("Quick prompt"))
        ui.click("Bots")
        ui.click("Library")
        assertEquals(before, tabListOffset(), 0.5f)
        close(controller)
    }

    private fun newThreadAndTheMachinePillGoThroughTheNavigator() {
        val controller = launch(null)
        // Bots: the header title is the machine pill (BotsTabScreen.tsx:761-774); it opens the fleet sheet.
        ui.click("All machines, 3 of 3 online")
        ui.assertShows("cc-03 (Linux Builder)")
        ui.click("cc-03 (Linux Builder)")
        ui.assertShows("cc-03 (Linux Builder), ")
        // Threads: New thread runs lane A9's startNewTask, a draft over Home (AdaptiveWorkspaceLayout.tsx:504-566).
        ui.click("Threads")
        ui.click("New thread")
        ui.assertShows("What should we build")
        back(controller)
        ui.assertShows("Load older threads")
        close(controller)
    }

    private fun unregisteredDestinationsHaveNoControlsAndHiddenTabsShowNoSheets() {
        val controller = launch(null)
        // Lane 12F2 registered GoatBot: a bot card opens that bot's GOAT Bot chat (BotsTabScreen.tsx:495-507), never
        // a thread in its place (pass-3 N1-03; the unregistered case is WorkspaceShellRulesTest's).
        ui.click("Android Release Bot")
        val shell = ViewModelProvider(controller.get())[si.goat.mobile.navigation.GoatShellViewModel::class.java].navigation
        val opened = shell.stack.single().route as si.goat.mobile.navigation.GoatRoute.GoatBot
        assertTrue("the bot's own chat", opened.botId != null)
        back(controller)
        ui.click("Quick prompt")
        ui.assertShows("Quick prompt · Android Release Bot")
        // A warm tab link while the sheet is open: the hidden Bots pane keeps the sheet's state, not its window.
        controller.newIntent(Intent(Intent.ACTION_VIEW, Uri.parse("goat2-preview://library")))
        ui.settle()
        ui.assertShows("Workspace library")
        assertFalse(ui.describeClickables().contains("Task prompt"))
        // Library: only sections with a registered route are tap targets; RN's Library has no Archive section.
        assertTrue(ui.describeClickables().contains("Pull Requests"))
        assertFalse(ui.describeClickables().contains("Archive"))
        // Back returns to Bots, where the retained sheet shows again.
        back(controller)
        ui.assertShows("Quick prompt · Android Release Bot")
        close(controller)
    }

    /**
     * RN's "Pair another machine" opens Add Environment with intent add-server (SettingsEnvironmentsRouteScreen.tsx:271),
     * so pairing adds a machine. The trunk passed no intent and, with a saved hub, landed on Change machine, which
     * removes the current machine after pairing (pass-4 N5-105). Pair a machine in the account menu passes none, as RN
     * (AccountMenuPopover.tsx:339-344), so it still changes the machine.
     */
    private fun libraryPairAnotherMachineAddsAServerAndTheTabPairButtonsChangeTheMachine() {
        val controller = launch("goat2-preview://library")
        ui.assertShows("Workspace library")
        ui.click("Pair another machine")
        ui.assertShows("then scan the QR code")
        assertFalse("add-server never shows Change machine", ui.isShowing("Change machine"))
        assertFalse(ui.isShowing("Your current machine is removed"))
        // Add Environment opens over the Settings list (openSettings), so Back returns there, then Home.
        back(controller)
        ui.assertShows("Search settings")
        back(controller)
        ui.click("Account menu")
        ui.click("Pair a machine")
        ui.assertShows("Change machine")
        close(controller)
    }

    /**
     * Pass-5 N6-103: the usage widget fires <app scheme>://settings/usage?tab=limits (UsageScreen.kt usageWidgetDeepLinkUrl).
     * The link opens Usage with its tab param from a cold start and on the running app.
     */
    private fun theUsageWidgetLinkOpensUsageOnLimitsColdAndWarm() {
        val link = "${si.goat.mobile.BuildConfig.APP_SCHEME}://settings/usage?tab=limits"
        fun topRoute(controller: ActivityController<MainActivity>) =
            ViewModelProvider(controller.get())[si.goat.mobile.navigation.GoatShellViewModel::class.java].navigation.stack.last().route
        val usage = checkNotNull(si.goat.mobile.navigation.GoatRoute.settingsPageRoute(
            si.goat.mobile.navigation.GoatRouteName.SettingsUsage,
            si.goat.mobile.navigation.GoatRouteParams(mapOf("tab" to "limits")),
        ))
        val cold = launch(link)
        assertEquals(usage, topRoute(cold))
        ui.assertShows("Usage")
        close(cold)

        val warm = launch(null)
        ui.assertShows("Android Release Bot")
        warm.newIntent(Intent(Intent.ACTION_VIEW, Uri.parse(link)))
        ui.settle()
        assertEquals(usage, topRoute(warm))
        ui.assertShows("Usage")
        close(warm)
    }

    /**
     * RN Back on Threads with search open cancels the search before the return to Bots (ThreadsTabHeader.tsx:62-78,
     * WorkspaceRootScreen.android.tsx:84-94); the system closes the keyboard on the first Back itself.
     */
    private fun backClearsTheThreadsSearchBeforeReturningToBots() {
        val controller = launch(null)
        ui.click("Threads")
        ui.typeInto("Search threads, projects, or snippets", "jitter")
        ui.assertShows("Pen relay reconnect jitter investigation")
        assertFalse(ui.isShowing("Team release notes draft"))
        back(controller)
        // Search cancelled, still on Threads.
        ui.assertShows("Team release notes draft")
        ui.assertShows("Load older threads")
        back(controller)
        ui.assertShows("Android Release Bot")
        close(controller)
    }

    /**
     * Lists scroll under the floating dock with RN's bottom clearance (BotsTabScreen.tsx:784,
     * WorkspaceRootScreen.android.tsx:183-209): at the end of the list the last item sits above the dock.
     */
    private fun theLastListItemClearsTheFloatingDock() {
        val controller = launch(null)
        // Library is the demo tab whose list is taller than the window.
        ui.click("Library")
        fun descendants(node: SemanticsNode): List<SemanticsNode> = node.children.flatMap { listOf(it) + descendants(it) }
        // The Library list, found by its first section title before scrolling moves that title out of the list.
        val listId = scrollables().single { list -> descendants(list).any { node -> ui.labelsOf(node).any { it == "Workspace library" } } }.id
        scrollables().single { it.id == listId }.config[SemanticsActions.ScrollBy].action!!.invoke(0f, 100_000f)
        ui.settle()
        val list = scrollables().single { it.id == listId }
        val lastBottom = descendants(list).maxOf { it.boundsInRoot.bottom }
        val dockTop = ui.topOf("Bots")
        assertTrue(
            "the end of the scrolled Library list sits above the dock (last item bottom $lastBottom, dock top $dockTop, list bottom ${list.boundsInRoot.bottom})",
            lastBottom <= dockTop,
        )
        close(controller)
    }

    /** Lane A12's artifact notice is mounted over the running workspace (RN Stack.tsx:587, pass-8 N9-303). */
    private fun artifactNoticesShowOverTheWorkspace() {
        val controller = launch(null)
        val store = si.goat.mobile.features.artifacts.ArtifactNoticeStore
        try {
            store.setNotice("Artifact deleted")
            ui.assertShows("Artifact deleted")
        } finally {
            store.clear()
        }
        close(controller)
    }

    /** RN keeps unsent drafts for the session (App.tsx:323): a rotation or theme change keeps them (pass-13 N14-308). */
    private fun anUnsentDraftSurvivesRecreation() {
        val controller = launch("goat2-preview://threads/env-office/thread-m3b")
        ui.assertShows("Open Files")
        val field = "Message GOAT 2 (@mention, /slash)"
        ui.typeInto(field, "keep this draft")
        controller.recreate()
        removeWindowsExcept(controller.get().window.decorView)
        ui.settle()
        assertEquals("keep this draft", ui.editableText(field))
        close(controller)
    }

    private fun phonesRequestPortrait() {
        val controller = launch(null)
        assertEquals(ActivityInfo.SCREEN_ORIENTATION_PORTRAIT, controller.get().requestedOrientation)
        close(controller)
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun scrollables(): List<SemanticsNode> = ui.rootViews().flatMap { root ->
        composeRoots(root).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
        }
    }.filter { it.config.getOrNull(SemanticsProperties.VerticalScrollAxisRange) != null && it.config.getOrNull(SemanticsActions.ScrollBy) != null }

    private fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is android.view.ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    /** The selected tab's list: the tallest vertical scroller on screen (hidden panes have no semantics). */
    private fun tabList(): SemanticsNode = scrollables()
        .filter { it.config[SemanticsProperties.VerticalScrollAxisRange].maxValue() > 0f }
        .maxBy { it.boundsInRoot.height }

    private fun tabListOffset(): Float = tabList().config[SemanticsProperties.VerticalScrollAxisRange].value()

    private fun scrollTabList(by: Float): Float {
        tabList().config[SemanticsActions.ScrollBy].action!!.invoke(0f, by)
        ui.settle()
        return tabListOffset()
    }
}
