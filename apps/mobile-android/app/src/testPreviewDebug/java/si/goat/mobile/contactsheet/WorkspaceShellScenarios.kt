package si.goat.mobile.contactsheet

import android.content.Intent
import android.net.Uri
import android.view.View
import androidx.lifecycle.ViewModelProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.robolectric.android.controller.ActivityController
import si.goat.mobile.app.MainActivity
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder

/** The phone shell in the running app: links, recreation, the thread search, drafts and pairing. Called from WorkspaceNavigationRobolectricTest. */
internal class WorkspaceShellScenarios(
    private val ui: ComposeWindowDriver,
    private val launch: (String?) -> ActivityController<MainActivity>,
    private val removeWindowsExcept: (View?) -> Unit,
) {
    fun runAll() {
        linksSelectTabsOpenThreadsAndAreNotReplayedOnRecreation()
        threadsFilterAndActionsSurviveRecreation()
        libraryPairAnotherMachineAddsAServerAndTheTabPairButtonsChangeTheMachine()
        backClearsTheThreadsSearchBeforeReturningToBots()
        anUnsentDraftSurvivesRecreation()
    }

    private fun close(controller: ActivityController<MainActivity>) {
        controller.pause().stop().destroy()
        removeWindowsExcept(null)
    }

    private fun back(controller: ActivityController<MainActivity>) {
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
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
        ui.click("All projects")
        ui.click("goat")
        controller.recreate()
        removeWindowsExcept(controller.get().window.decorView)
        ui.settle()
        val holder = ViewModelProvider(controller.get())[WorkspaceTabViewModelsHolder::class.java]
        assertEquals("goat", holder.currentModels.threads.uiState.value.selectedProjectKey)
        // A row tapped after recreation reaches the new activity's navigator.
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Open Files")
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

    /** RN keeps unsent drafts for the session (App.tsx:323): a rotation or theme change keeps them (pass-13 N14-308). */
    private fun anUnsentDraftSurvivesRecreation() {
        val controller = launch("goat2-preview://threads/env-office/thread-m3b")
        ui.assertShows("Open Files")
        val field = "Decline with feedback"
        ui.typeInto(field, "keep this draft")
        controller.recreate()
        removeWindowsExcept(controller.get().window.decorView)
        ui.settle()
        assertEquals("keep this draft", ui.editableText(field))
        close(controller)
    }
}
