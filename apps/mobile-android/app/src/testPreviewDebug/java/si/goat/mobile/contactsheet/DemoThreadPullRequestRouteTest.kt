package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.prs.thread.ThreadPullRequestsSheet
import si.goat.mobile.navigation.*
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class DemoThreadPullRequestRouteTest {
    @Test fun linkedDemoPullRequestsOpenOnTheThreadsMachine() {
        for ((number, title) in listOf(6541 to "Fix relay reconnect backoff", 6550 to "Settings: notification privacy copy")) {
            val client = PreviewGoatCoreClient()
            val ref = GoatThreadRef("host-mac-lan", "thread-m3b")
            assertTrue(runBlocking { client.linkThreadPullRequest(ref.environmentId, ref.threadId, "#$number") } is CoreValueResult.Success)
            val registry = GoatDestinationRegistry().apply {
                register(GoatRouteName.ThreadPullRequests) { }
                register(GoatRouteName.PullRequest) { }
            }
            val navigator = GoatNavigator(GoatNavigationState(), registry)
            navigator.navigate(GoatRoute.ThreadPullRequests(ref))
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            val host = DeterministicComposeHost(controller.get()) {
                GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator) { ThreadPullRequestsSheet(ref, client) } }
            }
            try {
                val ui = ComposeWindowDriver(host.clock)
                ui.settle()
                ui.assertShows("Linked pull requests")
                ui.clickContaining(title)
                assertEquals(GoatRoute.PullRequest("host-mac-lan", "proj-goat", "goat-si/goat", number), navigator.topRoute)
            } finally { host.dispose(); controller.pause().stop().destroy() }
        }
    }
}
