package si.goat.mobile.contactsheet

import android.content.res.Resources
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.ui.platform.ComposeView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import java.io.File
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import androidx.activity.ComponentActivity
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.designsystem.components.fleet.FleetSwitcherSheet
import si.goat.mobile.designsystem.components.fleet.MachinePill
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class FleetRenderTest {
    @Test fun rendersFleetInBothThemes() {
        for (dark in listOf(false, true)) {
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            val activity = controller.get()
            val driver = ComposeWindowDriver()
            val metrics = Resources.getSystem().displayMetrics
            val suffix = if (dark) "dark" else "light"
            fun shot(name: String, clock: BroadcastFrameClock? = null) {
                driver.settle()
                driver.rootViews().forEach { it.findFocus()?.clearFocus() }
                if (clock != null) {
                    val frame = System.nanoTime() + 2_000_000_000L
                    repeat(10) { clock.sendFrame(frame + it * 16_000_000L); driver.settle(millis = 16) }
                }
                driver.settle()
                driver.writePng(driver.render(metrics.widthPixels, metrics.heightPixels), File("build/outputs/a2-fleet/$name-$suffix.png"))
            }
            activity.setContent {
                GoatNativeTheme(darkTheme = dark) {
                    Surface(Modifier.fillMaxSize()) { Column(Modifier.padding(16.dp)) {
                        MachinePill(null, 0, 0, onClick = {})
                        MachinePill("Studio", 1, 2, needsYouCount = 1, onClick = {})
                        MachinePill(null, 1, 2, active = true, onClick = {})
                        MachinePill("Laptop", 0, 1, onClick = {})
                    } }
                }
            }
            driver.settle()
            driver.assertShows("Studio, 1 of 2 online")
            shot("pill-states")
            controller.pause().stop().destroy()
            val sheetController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            val clock = BroadcastFrameClock()
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
            val recomposer = Recomposer(scope.coroutineContext)
            scope.launch { recomposer.runRecomposeAndApplyChanges() }
            val view = ComposeView(sheetController.get())
            view.setParentCompositionContext(recomposer)
            view.setContent {
                GoatNativeTheme(darkTheme = dark) {
                    Surface(Modifier.fillMaxSize()) {}
                    FleetSwitcherSheet(machines = listOf(FleetMachine("studio", "Studio", FleetStatus.ONLINE, waitingCount = 2),
                        FleetMachine("laptop", "Laptop", FleetStatus.OFFLINE)), allowAllOption = true,
                        pinnedIds = listOf("studio"), onTogglePin = {}, onClose = {}, onSelect = {}, onPair = {})
                }
            }
            sheetController.get().setContentView(view)
            val start = System.nanoTime()
            repeat(100) { clock.sendFrame(start + it * 16_000_000L); driver.settle(millis = 16) }
            driver.assertShows("Search machines")
            shot("sheet", clock)
            scope.cancel()
            sheetController.pause().stop().destroy()
        }
    }
}
