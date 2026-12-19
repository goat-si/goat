package si.goat.mobile.contactsheet

import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.Composable
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.ui.platform.ComposeView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import androidx.compose.material3.TextButton
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode
import androidx.activity.ComponentActivity
import si.goat.mobile.core.FleetMachine
import si.goat.mobile.core.FleetStatus
import si.goat.mobile.ui.components.fleet.FleetSwitcherSheet
import si.goat.mobile.ui.components.fleet.MachinePill
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.workspace.WorkspaceTabHeader

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@LooperMode(LooperMode.Mode.PAUSED)
class FleetComponentsTest {
    @Test @Config(qualifiers = "ko-w411dp-h891dp-xhdpi")
    fun emptyMachinePillUsesTheRnKoreanCopy() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent { GoatNativeTheme { MachinePill(null, 0, 0, onClick = {}) } }
        ComposeWindowDriver().apply { settle(); assertShows("기기 연결") }
        controller.pause().stop().destroy()
    }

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

    @Test fun driverObservesComposeStateChanges() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val state = mutableStateOf(false)
        val (clock, scope) = controller.get().deterministicContent { GoatNativeTheme { TextButton(onClick = { state.value = true }) { Text(if (state.value) "After" else "Before") } } }
        val ui = ComposeWindowDriver()
        driveFrames(clock, ui)
        ui.click("Before")
        Snapshot.sendApplyNotifications()
        driveFrames(clock, ui)
        check(state.value)
        ui.assertShows("After")
        scope.cancel()
        controller.pause().stop().destroy()
    }
    @Test fun sheetSelectionAndPairCloseBeforePairing() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val actions = mutableListOf<String>()
        controller.get().setContent {
            GoatNativeTheme { FleetSwitcherSheet(
                machines = listOf(FleetMachine("a", "Alpha", FleetStatus.ONLINE)), allowAllOption = true,
                onClose = { actions.add("close") }, onSelect = { actions.add("select:$it") },
                onPair = { actions.add("pair") },
            ) }
        }
        val ui = ComposeWindowDriver()
        ui.settle()
        ui.click("Pair machine")
        check(actions == listOf("close", "pair")) { actions }
        controller.pause().stop().destroy()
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
        ui.click("Set Studio as Hub")
        Snapshot.sendApplyNotifications()
        driveFrames(clock, ui)
        check(promoted.isEmpty())
        ui.assertShows("Set Studio as Hub?")
        ui.click("Set as Hub")
        check(promoted == listOf("new"))
        scope.cancel()
        controller.pause().stop().destroy()
    }

    @Test fun customHeaderTitleReplacesPlainTitle() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme { WorkspaceTabHeader(title = "Bots", accountInitial = "G", onOpenAccount = {}, titleSlot = { Text("Fleet title") }) }
        }
        ComposeWindowDriver().apply { settle(); assertShows("Fleet title") }
        controller.pause().stop().destroy()
    }

    @Test fun pillAnnouncesTheFleetAndEmptyState() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        activity.setContent { GoatNativeTheme { MachinePill(null, 0, 0, onClick = {}) } }
        val ui = ComposeWindowDriver()
        ui.settle()
        ui.assertShows("Pair machine")
        controller.pause().stop().destroy()
        val studioController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        studioController.get().setContent { GoatNativeTheme { MachinePill("Studio", 1, 2, onClick = {}) } }
        ComposeWindowDriver().apply { settle(); assertShows("Studio, 1 of 2 online") }
        studioController.pause().stop().destroy()
    }

    @Test fun sheetAllOptionAndCallerOrder() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        val machines = listOf(FleetMachine("z", "Zulu", FleetStatus.OFFLINE), FleetMachine("a", "Alpha", FleetStatus.ONLINE))
        activity.setContent { GoatNativeTheme { FleetSwitcherSheet(machines = machines, allowAllOption = true, preserveOrder = true, onClose = {}, onSelect = {}, onPair = {}) } }
        val ui = ComposeWindowDriver()
        ui.settle()
        ui.assertShows("All machines")
        val clickables = ui.describeClickables()
        check(clickables.indexOf("Zulu") < clickables.indexOf("Alpha")) { clickables }
        controller.pause().stop().destroy()
    }

    @Test fun sheetOmitsAllOptionWhenDisabled() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme { FleetSwitcherSheet(machines = listOf(FleetMachine("a", "Alpha", FleetStatus.ONLINE)), allowAllOption = false, onClose = {}, onSelect = {}, onPair = {}) }
        }
        val ui = ComposeWindowDriver()
        ui.settle()
        check(!ui.describeClickables().contains("All machines"))
        controller.pause().stop().destroy()
    }
}
