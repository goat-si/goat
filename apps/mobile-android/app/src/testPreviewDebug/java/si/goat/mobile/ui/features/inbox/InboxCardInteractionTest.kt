package si.goat.mobile.ui.features.inbox

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.contactsheet.ComposeWindowDriver
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.fleet.LocalFleetSelectionStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.inbox.InboxScreen
import si.goat.mobile.features.inbox.SplitDecisionInboxEntry
import si.goat.mobile.features.inbox.registerInboxDestinations

/** Exercise the production composition and queue through accessible taps, without rendering captures. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "en-w411dp-h891dp-xhdpi")
class InboxCardInteractionTest {
    @Test fun groupedActionsAndSplitEntryFollowTheCurrentQueue() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val client = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply { registerInboxDestinations(client) }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val fleet = FleetSelectionStore(InMemoryFleetKeyValueStore())
        val ui = ComposeWindowDriver()
        try {
            activity.get().setContent {
                CompositionLocalProvider(
                    LocalGoatNavigator provides navigator,
                    LocalFleetSelectionStore provides fleet,
                ) {
                    GoatNativeTheme {
                        androidx.compose.foundation.layout.Column {
                            SplitDecisionInboxEntry(client)
                            InboxScreen(client, {}, {})
                        }
                    }
                }
            }
            ui.settle()
            ui.click("Choose a build target, Decision")
            ui.click("iOS")
            assertTrue(client.inboxQueue.value.items.any { it.id == "decision" })
            ui.click("Submit decision")
            assertFalse(client.inboxQueue.value.items.any { it.id == "decision" })
            ui.click("Review the build, Handoff")
            ui.click("Review request")
            assertTrue(client.inboxQueue.value.items.single { it.id == "handoff" }.handoffOpened)
            ui.click("I've completed this step")
            ui.click("Sign-in code, Secret")
            ui.click("Decline")
            assertEquals(listOf("approval", "question"), client.inboxQueue.value.items.map { it.id })
            ui.click("2 decisions waiting")
            assertEquals(GoatRoute.Decisions, navigator.topRoute)
        } finally {
            activity.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idle()
        }
    }
}
