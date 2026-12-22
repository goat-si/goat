package si.goat.mobile.ui.features.threads

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.rememberCoroutineScope
import java.time.Duration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandRegistry
import si.goat.mobile.features.adaptive.keyboard.LocalHardwareKeyboardCommands
import si.goat.mobile.designsystem.components.fleet.LocalFleetSelectionStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.rememberThreadsViewModel

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ThreadsKeyboardSelectionTest {
    private fun waitUntil(done: () -> Boolean) {
        val main = shadowOf(Looper.getMainLooper())
        val end = System.nanoTime() + Duration.ofSeconds(10).toNanos()
        while (true) {
            main.idleFor(Duration.ofMillis(50))
            if (done() || System.nanoTime() > end) return
            // discipline-allow: test-fixed-sleep pause inside a wait that ends at its condition or after 10 s
            Thread.sleep(10)
        }
    }

    @Test fun shortcutsUseOnlyVisibleRowsAndRespectTheSharedMachine() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val main = shadowOf(Looper.getMainLooper())
        val commands = HardwareKeyboardCommandRegistry()
        val client = PreviewGoatCoreClient()
        val shell = FleetSelectionStore(InMemoryFleetKeyValueStore())
        val routes = GoatDestinationRegistry().apply { register(GoatRouteName.Thread) {} }
        val navigator = GoatNavigator(GoatNavigationState(), routes)
        lateinit var model: ThreadsViewModel
        try {
            controller.get().setContent {
                CompositionLocalProvider(
                    LocalGoatNavigator provides navigator,
                    LocalFleetSelectionStore provides shell,
                    LocalHardwareKeyboardCommands provides commands,
                ) {
                    GoatNativeTheme {
                        model = rememberThreadsViewModel(client, rememberCoroutineScope())
                        ThreadsScreen(client, {}, {}, model)
                    }
                }
            }
            main.idleFor(Duration.ofMillis(150))
            assertTrue(commands.dispatch(HardwareKeyboardCommand.FocusSearch))
            main.idleFor(Duration.ofMillis(100))
            assertTrue(model.uiState.value.isSearchOpen)
            model.cancelSearch()
            shell.select("host-cc03-ts")
            // The list is built on a background thread, which a loaded machine starts late.
            waitUntil { model.uiState.value.selectedMachineId == "host-cc03-ts" }
            assertEquals("host-cc03-ts", model.uiState.value.selectedMachineId)
            waitUntil { commands.dispatch(HardwareKeyboardCommand.ThreadJump1) }
            assertEquals("thread-pen-relay", navigator.topRoute?.threadRef?.threadId)
            assertEquals("host-cc03-ts", navigator.topRoute?.threadRef?.environmentId)
            assertFalse(commands.dispatch(HardwareKeyboardCommand.ThreadJump2))
        } finally {
            controller.pause().stop().destroy()
            main.idle()
        }
        assertTrue(commands.registeredCommands.isEmpty())
    }
}
