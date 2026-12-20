package si.goat.mobile

import android.content.Intent
import android.os.Looper
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.app.MainActivity

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class DemoLaunchDebugTest {

    @Test
    fun demoThreadUsesTheSameConnectedEnvironmentAsItsPullRequests() = runBlocking {
        val intent = Intent().putExtra(DemoLaunch.EXTRA_DEMO, true)
        val client = DemoLaunch.clientFor(intent, PenChannel.RELEASE) as PreviewGoatCoreClient
        val thread = client.workspace.value.threads.first { it.id == "thread-m3b" }
        val environments = (client.loadPullRequestEnvironments() as CoreValueResult.Success).value
        assertTrue(environments.any { it.id == thread.environmentId && it.connected })
        val links = (client.loadThreadPullRequests(thread.environmentId, thread.id) as CoreValueResult.Success).value
        assertTrue(links.any { it.snapshot?.title == "Android inline review and decisions" })
        assertTrue(client.loadThreadPullRequests("unknown-machine", thread.id) is CoreValueResult.Failure)
    }

    @Test
    fun demoExtraBootsOnPopulatedPreviewClient() {
        val intent = Intent().putExtra(DemoLaunch.EXTRA_DEMO, true)
        val client = DemoLaunch.clientFor(intent, PenChannel.RELEASE)

        assertTrue(client is PreviewGoatCoreClient)
        val workspace = client!!.workspace.value
        assertTrue(workspace.threads.isNotEmpty())
        assertTrue(workspace.bots.isNotEmpty())
    }

    @Test
    fun plainLaunchKeepsTheRealCoreClient() {
        assertNull(DemoLaunch.clientFor(Intent(), PenChannel.RELEASE))
        assertNull(DemoLaunch.clientFor(Intent().putExtra(DemoLaunch.EXTRA_DEMO, false), PenChannel.RELEASE))
        assertNull(DemoLaunch.clientFor(null, PenChannel.RELEASE))
    }

    @Test
    fun theDemoClientSurvivesActivityRecreation() {
        val intent = Intent(
            androidx.test.core.app.ApplicationProvider.getApplicationContext(),
            MainActivity::class.java,
        ).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val before = controller.get().activeCoreClient

        controller.recreate()

        assertSame(before, controller.get().activeCoreClient)
        controller.pause().stop().destroy()
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(100))
    }

    @Test
    fun activityStartedWithDemoExtraRendersThePreviewClient() {
        val intent = Intent(
            androidx.test.core.app.ApplicationProvider.getApplicationContext(),
            MainActivity::class.java,
        ).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()

        assertTrue(controller.get().activeCoreClient is PreviewGoatCoreClient)
        controller.pause().stop().destroy()
        // Let the disposed composition finish its pending frame (+16ms Choreographer vsync).
        // Robolectric drops queued main-looper work between tests, and a frame dropped that way
        // leaves Compose's process-wide UI dispatcher believing a frame is still scheduled, so
        // later Compose tests in this JVM never recompose.
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(100))
    }
}
