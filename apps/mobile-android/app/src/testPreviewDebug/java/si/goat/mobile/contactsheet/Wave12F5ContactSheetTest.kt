package si.goat.mobile.contactsheet

import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.pages.SettingsSubScreen
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Headless Light and Dark renders of Settings > Notifications with R13's lock-screen switch and "Alerts from
 * agents" (RN #6446). Images land in build/outputs/w12f5-evidence/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h1500dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Wave12F5ContactSheetTest {
    private val outputDir = File("build/outputs/w12f5-evidence")

    @Test
    fun notificationsRendersInLightAndDark() {
        outputDir.deleteRecursively()
        val written = listOf(false, true).map { dark ->
            val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService()).also { it.load() }
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).create()
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = dark) {
                    Surface(color = GoatTheme.colors.screen, modifier = Modifier.fillMaxSize()) {
                        SettingsSubScreen(
                            viewModel = vm,
                            route = SettingsRoute.NOTIFICATIONS,
                            actions = SettingsActions(canOpen = { true }, open = {}, back = {}),
                        )
                    }
                }
            }
            controller.start().resume().visible()
            val ui = ComposeWindowDriver()
            ui.settle()
            val metrics = Resources.getSystem().displayMetrics
            val file = File(outputDir, "headless-w12f5-settings-notifications-${if (dark) "dark" else "light"}.png")
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
            controller.pause().stop().destroy()
            file
        }
        assertTrue(written.all { it.length() > 0 })
    }
}
