package si.goat.mobile.contactsheet

import android.content.res.Resources
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.pairing.flow.PairingRouteParams
import si.goat.mobile.features.pairing.flow.PairingRouteScreen
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenMachinesSnapshot

/**
 * The first connection on a common narrower phone, headless in Light and Dark, with room for a 32 dp status bar and a
 * 24 dp gesture bar. The bars are not drawn. Images land in build/outputs/a5-evidence-360x800/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class FirstConnectionContactSheetTest {
    private object NoMachines : PairingHost {
        override val connections: StateFlow<PairingConnectionsSnapshot> = MutableStateFlow(PairingConnectionsSnapshot(loaded = true))
        override suspend fun listPenMachines() = CoreValueResult.Success(PenMachinesSnapshot(emptyList()))
    }

    @Test
    fun aNarrowPhoneRendersInLightAndDark() {
        val directory = File("build/outputs/a5-evidence-360x800").apply { deleteRecursively() }
        val files = listOf(false, true).map { dark -> File(directory, "headless-a5-first-connection-360x800-${if (dark) "dark" else "light"}.png").also { capture(dark, it) } }
        assertTrue(files.all { it.length() > 0 })
    }

    private fun capture(dark: Boolean, file: File) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).create()
        val activity = controller.get()
        shadowOf(activity.packageManager).setSystemFeature(android.content.pm.PackageManager.FEATURE_CAMERA_ANY, true)
        activity.setContent {
            GoatNativeTheme(darkTheme = dark) {
                Surface(color = GoatTheme.colors.screen, modifier = Modifier.fillMaxSize()) {
                    Box(Modifier.windowInsetsPadding(WindowInsets.statusBars)) {
                        PairingRouteScreen(host = NoMachines, penChannel = PenChannel.RELEASE, params = PairingRouteParams(), isFormSheet = false, onClose = {})
                    }
                }
            }
        }
        controller.start().resume().visible()
        val ui = ComposeWindowDriver()
        ui.settle()
        val bars = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, 64, 0, 0))
            .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, 48))
            .build()
        ViewCompat.dispatchApplyWindowInsets(activity.findViewById<ViewGroup>(android.R.id.content).getChildAt(0), bars)
        ui.settle()
        // The face sleeps for 0.8 s of real time here, then wakes up in frames of the test.
        Thread.sleep(1_000)
        ui.settle(3_000)
        val metrics = Resources.getSystem().displayMetrics
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
        controller.pause().stop().destroy()
    }
}
