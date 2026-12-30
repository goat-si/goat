package si.goat.mobile.contactsheet

import androidx.activity.compose.setContent
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.runtime.Composable
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.ui.platform.ComposeView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode
import androidx.activity.ComponentActivity
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.designsystem.components.fleet.FleetSwitcherSheet
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@LooperMode(LooperMode.Mode.PAUSED)
class FleetComponentsTest {
    private fun ComponentActivity.deterministicContent(content: @Composable () -> Unit): Pair<BroadcastFrameClock, CoroutineScope> {
        val clock = BroadcastFrameClock()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        val view = ComposeView(this)
        view.setParentCompositionContext(recomposer)
        view.setContent(content)
        setContentView(view)
        return clock to scope
    }

    private fun driveFrames(clock: BroadcastFrameClock, ui: ComposeWindowDriver) {
        val start = System.nanoTime()
        repeat(100) { clock.sendFrame(start + it * 16_000_000L); ui.settle(millis = 16) }
    }

    @Test fun hubPromotionRequiresConfirmation() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val promoted = mutableListOf<String>()
        val (clock, scope) = controller.get().deterministicContent {
            GoatNativeTheme { FleetSwitcherSheet(
                machines = listOf(FleetMachine("old", "Old Hub", FleetStatus.OFFLINE), FleetMachine("new", "Studio", FleetStatus.ONLINE)),
                hubId = "old", onSetHub = { promoted.add(it) }, onClose = {}, onSelect = {}, onPair = {},
            ) }
        }
        val ui = ComposeWindowDriver()
        driveFrames(clock, ui)
        ui.click("Set Studio as main computer")
        Snapshot.sendApplyNotifications()
        driveFrames(clock, ui)
        check(promoted.isEmpty())
        ui.assertShows("Set Studio as main computer?")
        ui.click("Set as main computer")
        check(promoted == listOf("new"))
        scope.cancel()
        controller.pause().stop().destroy()
    }
}
