package si.goat.mobile.contactsheet

import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.MainActivity
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.registerWorkspaceDestinations

/** The decision on screen stays when the queue is reordered, and Skip goes on to the next one. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class DecisionsContactSheetTest {
    @OptIn(ExperimentalComposeUiApi::class)
    @Test fun renderDecisionsInBothThemes() {
        for (dark in listOf(false, true)) {
            val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
            val client = PreviewGoatCoreClient()
            val loaded = client.inboxQueue.value
            client.setPreviewInboxQueue(loaded.copy(isLoading = true))
            val registry = GoatDestinationRegistry().apply {
                registerWorkspaceDestinations(client, ThreadDraftStore(), true) { null }
            }
            val navigator = GoatNavigator(GoatNavigationState(), registry)
            controller.get().setContent {
                GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                    GoatNavigationHost(navigator) { }
                }
            }
            val ui = ComposeWindowDriver()
            ui.settle()
            check(navigator.navigate(GoatRoute.Decisions))
            ui.settle()
            ui.assertShows("Loading decisions…")
            client.setPreviewInboxQueue(loaded)
            ui.settle()
            ui.assertShows("Pending questions, approvals and decisions from threads.")
            ui.assertShows("Run the release verification command.")
            ui.assertShows("Skip")
            val beforeReorder = client.inboxQueue.value
            client.setPreviewInboxQueue(beforeReorder.copy(items = beforeReorder.items.drop(1) + beforeReorder.items.first()))
            ui.settle()
            ui.assertShows("Run the release verification command.")
            ui.click("Skip")
            ui.assertShows("Which channel?")
            ui.click("Preview")
            check(client.inboxQueue.value.items.any { it.id == "question" })
            controller.pause().stop().destroy()
        }
    }
}
