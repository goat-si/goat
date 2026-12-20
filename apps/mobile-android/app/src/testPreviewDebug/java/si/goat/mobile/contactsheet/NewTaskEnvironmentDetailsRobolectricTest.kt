package si.goat.mobile.contactsheet

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.features.newtask.DelayedNewTaskClient
import si.goat.mobile.features.threads.newtask.startNewTask
import si.goat.mobile.navigation.GoatRoute

/**
 * Pass 6 N7-207 in the running app: a paired machine's row in Environment expands to its connection details and,
 * while it is not connected, Reconnect now (NewTaskContextPickerScreens.tsx:154-237).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskEnvironmentDetailsRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun aPairedMachineShowsItsConnectionDetailsAndReconnect() {
        val client = DelayedNewTaskClient().apply {
            editCatalog { catalog ->
                catalog.copy(
                    environments = catalog.environments.map {
                        if (it.environmentId == "host-cc03-ts") {
                            it.copy(phase = NewTaskConnectionPhase.OFFLINE, statusText = "Offline since 10:02", connectionError = "The relay refused the socket.")
                        } else {
                            it
                        }
                    },
                )
            }
        }
        val session = NewTaskUiSession(ui, client)
        assertTrue(session.nav.startNewTask(client.newTaskCatalog.value))
        ui.assertShows("What should we build")
        ui.click("Choose environment, Mac Studio (Office), connected")
        assertTrue(session.nav.topRoute is GoatRoute.NewTaskEnvironment)
        ui.click("Show connection details for cc-03 (Linux Builder)")
        ui.assertShows("The relay refused the socket.")
        ui.click("Reconnect now")
        assertEquals(listOf("host-cc03-ts"), client.reconnects)
        ui.click("Hide connection details for cc-03 (Linux Builder)")
        // A connected machine has no Reconnect now.
        ui.click("Show connection details for Mac Studio (Office)")
        assertTrue(ui.enabledStates("Reconnect now").isEmpty())
        session.close()
    }
}
