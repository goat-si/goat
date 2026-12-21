package si.goat.mobile.ui

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.SideEffect
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.designsystem.components.fleet.LocalFleetSelectionStore
import si.goat.mobile.navigation.WorkspaceFleetSelection
import java.time.Duration

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WorkspaceFleetScopeTest {
    @Test fun tabCompositionKeepsTheSelectionProvidedByTheShell() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val main = shadowOf(Looper.getMainLooper())
        val shell = FleetSelectionStore(InMemoryFleetKeyValueStore())
        shell.select("office")
        var tab: FleetSelectionStore? = null
        try {
            controller.get().setContent {
                CompositionLocalProvider(LocalFleetSelectionStore provides shell) {
                    WorkspaceFleetSelection {
                        val store = LocalFleetSelectionStore.current
                        SideEffect { tab = store }
                    }
                }
            }
            main.idleFor(Duration.ofMillis(100))
            assertEquals("office", tab?.state?.selectedMachineId)
            assertSame(shell, tab)
            requireNotNull(tab).select(null)
            assertEquals(null, shell.state.selectedMachineId)
        } finally {
            controller.pause().stop().destroy()
            main.idle()
        }
    }
}
