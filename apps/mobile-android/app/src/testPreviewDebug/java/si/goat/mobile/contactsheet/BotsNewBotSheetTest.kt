package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import android.view.View
import android.view.ViewGroup
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.activity.compose.setContent
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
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
import si.goat.mobile.features.bots.tab.BotsNewBotSheet
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class BotsNewBotSheetTest {
    @OptIn(ExperimentalComposeUiApi::class)
    private fun stateDescription(ui: ComposeWindowDriver, label: String): String? {
        fun owners(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { owners(view.getChildAt(it)) }
            else -> emptyList()
        }
        return ui.rootViews().flatMap(::owners).flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }
            .firstOrNull { label in ui.labelsOf(it) }?.config?.getOrNull(SemanticsProperties.StateDescription)
    }
    @Test fun offlineTargetCannotSubmit() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        var creates = 0
        controller.get().setContent { GoatNativeTheme {
            BotsNewBotSheet(initialName = "Helper", machineName = "Mac", busy = false, error = null,
                canSubmit = false, unavailableReason = "Unavailable while Mac is offline",
                onClose = {}, onCreate = { _, _, _ -> creates++ })
        } }
        val ui = ComposeWindowDriver(); ui.settle()
        ui.assertShows("Create")
        org.junit.Assert.assertEquals("Unavailable while Mac is offline", stateDescription(ui, "Create"))
        try { ui.click("Create") } catch (_: AssertionError) { /* A disabled action may be absent. */ }
        org.junit.Assert.assertEquals(0, creates)
        controller.pause().stop().destroy()
    }

    @Test fun machinePickerSelectsTheCreationTarget() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val chosen = mutableListOf<String>()
        val clock = BroadcastFrameClock()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        val view = ComposeView(controller.get())
        view.setParentCompositionContext(recomposer)
        view.setContent { GoatNativeTheme {
            BotsNewBotSheet(initialName = "New bot", machineName = "Mac", busy = false,
                error = null, machines = listOf(FleetMachine("a", "Mac", FleetStatus.ONLINE), FleetMachine("b", "Studio", FleetStatus.ONLINE)),
                onSelectMachine = { chosen.add(it) }, onClose = {}, onCreate = { _, _, _ -> })
        } }
        controller.get().setContentView(view)
        val ui = ComposeWindowDriver()
        fun frames() { val start = System.nanoTime(); repeat(100) { clock.sendFrame(start + it * 16_000_000L); ui.settle(millis = 16) } }
        frames(); ui.click("Mac"); Snapshot.sendApplyNotifications(); frames(); ui.click("Studio")
        org.junit.Assert.assertEquals(listOf("b"), chosen)
        scope.cancel(); controller.pause().stop().destroy()
    }

    @Test fun createSheetExposesItsProfileAndMoreFields() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val clock = BroadcastFrameClock()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        val view = ComposeView(controller.get())
        view.setParentCompositionContext(recomposer)
        view.setContent { GoatNativeTheme {
            BotsNewBotSheet(initialName = "New bot", machineName = "Mac", busy = false,
                error = null, onClose = {}, onCreate = { _, _, _ -> })
        } }
        controller.get().setContentView(view)
        val ui = ComposeWindowDriver()
        fun frames() {
            val start = System.nanoTime()
            repeat(100) { clock.sendFrame(start + it * 16_000_000L); ui.settle(millis = 16) }
        }
        frames()
        ui.assertShows("New bot")
        ui.assertShows("Avatar")
        ui.click("More")
        Snapshot.sendApplyNotifications()
        frames()
        ui.assertShows("Purpose")
        scope.cancel()
        controller.pause().stop().destroy()
    }
}
