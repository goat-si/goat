package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import org.junit.Assert.assertSame
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.designsystem.components.fleet.LocalFleetSelectionStore
import si.goat.mobile.navigation.WorkspaceFleetSelection

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WorkspaceFleetSelectionTest {
    @Test fun workspaceProvidesOneStoreAcrossRecomposition() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        var first: FleetSelectionStore? = null
        var current: FleetSelectionStore? = null
        var revision by mutableIntStateOf(0)
        val seen = mutableListOf<Int>()
        activity.get().setContent {
            WorkspaceFleetSelection {
                revision.let { seen.add(it); current = LocalFleetSelectionStore.current }
                if (first == null) first = current
            }
        }
        val ui = ComposeWindowDriver(); ui.settle()
        revision++
        ui.settle()
        assertNotNull(first)
        assertTrue(seen.contains(1))
        assertSame(first, current)
        activity.pause().stop().destroy()
    }
}
