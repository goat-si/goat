package si.goat.mobile.contactsheet

import android.os.Handler
import android.os.Looper
import kotlinx.coroutines.CompletableDeferred
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.newtask.startNewTask
import si.goat.mobile.navigation.GoatRoute

/**
 * Review P1-4: backing out of NewTaskEnvironmentScreen while openNewTaskFleetMachine is in flight
 * invalidates that open request so a late Done or Failed never hijacks the picker on reopen.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskAbandonedFleetOpenRobolectricTest {
    private val ui = ComposeWindowDriver()

    private class HeldFleetClient(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base {
        var pending = CompletableDeferred<CoreValueResult<Unit>>()

        override suspend fun openNewTaskFleetMachine(transportEnvironmentId: String, machineEnvironmentId: String): CoreValueResult<Unit> {
            val current = pending
            return current.await()
        }

        fun resolve(result: CoreValueResult<Unit>) {
            val current = pending
            pending = CompletableDeferred()
            Handler(Looper.getMainLooper()).post { current.complete(result) }
        }
    }

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun backingOutDuringFleetOpenDoesNotHijackEnvironmentPickerOnReopen() {
        val client = HeldFleetClient()
        val session = NewTaskUiSession(ui, client)
        try {
            assertTrue(session.nav.startNewTask(client.newTaskCatalog.value))
            ui.assertShows("What should we build")
            ui.click("Choose environment, Mac Studio (Office), connected")
            assertTrue(session.nav.topRoute is GoatRoute.NewTaskEnvironment)

            // Start opening Studio 2, then back out before it completes.
            ui.click("Studio 2", settleMillis = 0)
            session.back()
            assertTrue(session.nav.topRoute is GoatRoute.Thread)

            // Late success arrives after leaving the picker.
            client.resolve(CoreValueResult.Success(Unit))
            ui.settle()

            // Reopening Environment must stay on Environment and keep the draft on host-mac-lan.
            ui.click("Choose environment, Mac Studio (Office), connected")
            assertTrue("Abandoned fleet open hijacked navigation to ${session.nav.topRoute}", session.nav.topRoute is GoatRoute.NewTaskEnvironment)
            assertEquals("host-mac-lan", session.draft().environmentId)

            // Same for a late failure: backing out must not show a stale error on reopen.
            ui.click("Studio 2", settleMillis = 0)
            session.back()
            client.resolve(CoreValueResult.Failure("Studio 2 timed out."))
            ui.settle()

            ui.click("Choose environment, Mac Studio (Office), connected")
            assertTrue(session.nav.topRoute is GoatRoute.NewTaskEnvironment)
            assertTrue("Stale fleet error dialog appeared on reopen", ui.enabledStates("OK").isEmpty())
        } finally {
            session.close()
        }
    }
}
