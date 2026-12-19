package si.goat.mobile.contactsheet

import android.content.Intent
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.After
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.android.controller.ActivityController
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.FleetPreferences
import si.goat.mobile.core.FleetSelectionStore
import si.goat.mobile.core.InboxResponseCapability
import si.goat.mobile.core.InboxApprovalOption
import si.goat.mobile.core.InboxApprovalFullAccessOverride
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.ui.features.inbox.InboxScreen
import si.goat.mobile.ui.theme.GoatNativeTheme

/** Interaction expectations from RN InboxTabScreen.tsx:1072-1200, 1261-1292, 1395-1543. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class InboxInteractionTest {
    private var activityController: ActivityController<MainActivity>? = null

    @After fun closeActivity() {
        activityController?.pause()?.stop()?.destroy()
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun node(ui: ComposeWindowDriver, label: String): SemanticsNode {
        fun owners(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { owners(view.getChildAt(it)) }
            else -> emptyList()
        }
        val nodes = ui.rootViews().flatMap(::owners).flatMap {
            it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
        return nodes.firstOrNull { label in ui.labelsOf(it) }
            ?: throw AssertionError("Missing '$label'")
    }

    private fun assertDisabled(ui: ComposeWindowDriver, label: String) {
        assertEquals(true, node(ui, label).config.getOrNull(SemanticsProperties.Disabled) != null)
    }

    private fun start(): Pair<ComposeWindowDriver, PreviewGoatCoreClient> {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        activityController = controller
        val activity = controller.get()
        FleetSelectionStore(FleetPreferences(activity.getSharedPreferences("goat.fleet.ui", 0))).select(null)
        val ui = ComposeWindowDriver()
        ui.settle()
        ui.click("Inbox")
        return ui to (activity.activeCoreClient as PreviewGoatCoreClient)
    }

    @Test fun groupedApprovalOffersUndo() {
        val (ui, client) = start()
        ui.click("Run release checks, Approval")
        ui.click("Allow once")
        ui.assertShows("Approved · Undo")
        ui.click("Undo Run release checks")
        ui.settle(4_000)
        assertEquals(true, client.inboxQueue.value.items.any { it.id == "approval" })
    }

    @Test fun groupedApprovalCommitsAfterUndoWindow() {
        val (ui, client) = start()
        ui.click("Run release checks, Approval")
        ui.click("Allow once")
        assertEquals(true, client.inboxQueue.value.items.any { it.id == "approval" })
        ui.settle(4_000)
        assertEquals(false, client.inboxQueue.value.items.any { it.id == "approval" })
    }

    @Test fun backgroundingFlushesAStagedApproval() {
        val (ui, client) = start()
        ui.click("Run release checks, Approval")
        ui.click("Allow once")
        val controller = requireNotNull(activityController)
        controller.pause().stop()
        ui.settle()
        assertEquals(false, client.inboxQueue.value.items.any { it.id == "approval" })
        controller.destroy()
        activityController = null
    }

    @Test fun navigatingAwayFlushesAStagedApproval() {
        val client = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply { register(GoatRouteName.Notes) { Text("Notes") } }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        activityController = controller
        FleetSelectionStore(FleetPreferences(controller.get().getSharedPreferences("goat.fleet.ui", 0))).select(null)
        controller.get().setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(navigator) { InboxScreen(client, onOpenPairing = {}, onOpenThread = {}) }
            }
        }
        val ui = ComposeWindowDriver()
        ui.settle()
        ui.click("Run release checks, Approval")
        ui.click("Allow once")
        navigator.navigate(GoatRoute.Notes)
        ui.settle()
        assertEquals(false, client.inboxQueue.value.items.any { it.id == "approval" })
    }

    @Test fun openThreadUsesTheRequestEnvironmentRatherThanTheMachineFilter() {
        val client = PreviewGoatCoreClient()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(items = snapshot.items.map {
            if (it.id == "approval") it.copy(machineId = "remote-machine", environmentId = "relay-environment") else it
        }))
        val registry = GoatDestinationRegistry().apply { register(GoatRouteName.Thread) { Text("Thread") } }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        activityController = controller
        FleetSelectionStore(FleetPreferences(controller.get().getSharedPreferences("goat.fleet.ui", 0))).select(null)
        controller.get().setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(navigator) { InboxScreen(client, onOpenPairing = {}, onOpenThread = {}) }
            }
        }
        val ui = ComposeWindowDriver()
        ui.settle()
        ui.click("Run release checks, Approval")
        ui.click("Open thread")
        val route = navigator.stack.last().route as GoatRoute.Thread
        val target = route.target as GoatThreadTarget.Existing
        assertEquals("relay-environment", target.ref.environmentId)
        assertEquals("thread-m3b", target.ref.threadId)
    }

    @Test fun focusCanRespondWhileAGroupedChoiceIsStaged() {
        val (ui, client) = start()
        ui.click("Run release checks, Approval")
        ui.click("Allow once")
        ui.click("Focus")
        ui.click("Allow once")
        assertEquals(false, client.inboxQueue.value.items.any { it.id == "approval" })
    }

    @Test fun questionOptionEditsDraftUntilSubmit() {
        val (ui, client) = start()
        ui.click("Choose release settings, Question")
        ui.click("Preview")
        ui.click("Yes")
        assertEquals(true, client.inboxQueue.value.items.any { it.id == "question" })
        ui.click("Submit answers")
        assertEquals(false, client.inboxQueue.value.items.any { it.id == "question" })
    }

    @Test fun questionDraftSurvivesSwitchingTabs() {
        val (ui, client) = start()
        ui.click("Choose release settings, Question")
        ui.click("Preview")
        ui.click("Yes")
        ui.click("Threads")
        ui.click("Inbox")
        ui.click("Choose release settings, Question")
        ui.click("Submit answers")
        assertEquals(false, client.inboxQueue.value.items.any { it.id == "question" })
    }

    @Test fun focusModeSurvivesSwitchingTabs() {
        val (ui) = start()
        assertEquals(Role.Tab, node(ui, "Focus").config.getOrNull(SemanticsProperties.Role))
        ui.click("Focus")
        ui.assertShows("1 of 5")
        ui.click("Threads")
        ui.click("Inbox")
        ui.assertShows("1 of 5")
    }

    @Test fun focusAdvancesThroughQueue() {
        val (ui) = start()
        ui.click("Focus")
        ui.assertShows("1 of 5")
        ui.click("Next")
        ui.assertShows("Answer to continue")
        ui.assertShows("1 of 5")
    }

    @Test fun focusSignInUsesSpecializedApprovalLabels() {
        val (ui, client) = start()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(items = snapshot.items.map {
            if (it.id == "approval") it.copy(approvalAppName = "Sign in", approvalOptions = null) else it
        }))
        ui.settle()
        ui.click("Focus")
        ui.assertShows("Continue")
        ui.assertShows("Cancel")
    }

    @Test fun focusKeepsTheRequestSelectedInGroupedMode() {
        val (ui) = start()
        ui.click("Choose release settings, Question")
        ui.click("Focus")
        ui.assertShows("2 of 5")
        ui.assertShows("Answer to continue")
    }

    @Test fun focusShowsCheckingForAnUnresolvedSelection() {
        val (ui, client) = start()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(checkingItem = snapshot.items.first().copy(id = "checking")))
        ui.settle()
        ui.click("Focus")
        ui.assertShows("Checking…")
        ui.assertShows("Checking this decision before you answer.")
        assertDisabled(ui, "Allow once")
        ui.click("Next")
        ui.assertShows("1 of 5")
    }

    @Test fun pausedApprovalExplainsWhyItCannotBeAnswered() {
        val (ui, client) = start()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(items = snapshot.items.map {
            if (it.id == "approval") it.copy(paused = true) else it
        }))
        ui.settle()
        ui.click("Run release checks, Approval")
        ui.assertShows("Checking this decision before you answer.")
        assertDisabled(ui, "Allow once")
    }

    @Test fun unavailableApprovalActionsStayDisabled() {
        val (ui, client) = start()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(items = snapshot.items.map {
            if (it.id == "approval") it.copy(canOperate = false) else it
        }))
        ui.settle()
        ui.click("Run release checks, Approval")
        assertDisabled(ui, "Allow once")
    }

    @Test fun nonLiveApprovalActionsStayDisabled() {
        val (ui, client) = start()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(items = snapshot.items.map {
            if (it.id == "approval") it.copy(responseCapability = InboxResponseCapability.OTHER) else it
        }))
        ui.settle()
        ui.click("Run release checks, Approval")
        assertDisabled(ui, "Allow once")
    }

    @Test fun failedStagedApprovalShowsErrorEvenAfterRowCollapses() {
        val (ui, client) = start()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(items = snapshot.items.map {
            if (it.id == "approval") it.copy(responseCapability = null) else it
        }))
        ui.settle()
        ui.click("Run release checks, Approval")
        ui.click("Allow once")
        ui.settle(4_000)
        ui.assertShows("This decision is no longer available to answer. Open its thread to continue.")
    }

    @Test fun focusExplainsWhenApprovalIsNoLongerLive() {
        val (ui, client) = start()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(items = snapshot.items.map {
            if (it.id == "approval") it.copy(responseCapability = InboxResponseCapability.OTHER) else it
        }))
        ui.settle()
        ui.click("Focus")
        ui.assertShows("The provider process for this request is no longer available.")
        assertDisabled(ui, "Allow once")
    }

    @Test fun focusShowsProviderApprovalWarning() {
        val (ui, client) = start()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(items = snapshot.items.map {
            if (it.id == "approval") it.copy(approvalOptions = listOf(
                InboxApprovalOption("accept", "Allow once", "Review this command first."))) else it
        }))
        ui.settle()
        ui.click("Focus")
        ui.assertShows("Review this command first.")
    }

    @Test fun focusShowsFullAccessExplanationOnRequest() {
        val (ui, client) = start()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(items = snapshot.items.map {
            if (it.id == "approval") it.copy(approvalFullAccessOverride = InboxApprovalFullAccessOverride.ASK_RULE) else it
        }))
        ui.settle()
        ui.click("Focus")
        ui.click("Why am I being asked this?")
        ui.assertShows("Full access skips approvals, but an ask rule")
    }
}
