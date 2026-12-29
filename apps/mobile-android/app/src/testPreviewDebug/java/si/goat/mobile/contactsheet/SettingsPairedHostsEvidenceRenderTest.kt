package si.goat.mobile.contactsheet

import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import java.io.File
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.SettingsHubInputs
import si.goat.mobile.features.settings.SettingsMachine
import si.goat.mobile.features.settings.SettingsNotificationPermission
import si.goat.mobile.features.settings.SettingsNotificationPrefs
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.machines.SettingsHubScreen
import si.goat.mobile.features.settings.pages.SettingsSubScreen
import si.goat.mobile.preview.SettingsSuiteFixtures

/**
 * Headless Light and Dark Korean evidence renders of Android Settings Hub and Paired Hosts
 * showing both the stale 0-host state (before fix) and the live paired/connected state (after fix).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko-rKR-w411dp-h915dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SettingsPairedHostsEvidenceRenderTest {
    private val outputDir = File("build/outputs/settings-paired-hosts-evidence")
    private val written = mutableListOf<File>()
    private val actions = SettingsActions(canOpen = { true }, open = {}, back = {})

    @Test
    fun renderSettingsHubAndPairedHostsLightAndDark() {
        val prevLocale = Locale.getDefault()
        Locale.setDefault(Locale.KOREA)
        outputDir.deleteRecursively()
        try {
            val base = SettingsSuiteFixtures.snapshot()
            val staleBefore = base.copy(
                environments = emptyList(),
                machines = emptyList(),
                hubInputs = base.hubInputs.copy(pairedCount = 0, fleetCount = 0),
                notifications = SettingsNotificationPrefs(
                    botAlertsOnDevice = true,
                    permission = SettingsNotificationPermission.NOT_ASKED,
                ),
            )
            val liveEnvs = listOf(
                SettingsEnvironment(
                    id = "env-mbp-hub",
                    label = "mbp-hub",
                    kind = SettingsEnvironmentKind.GOAT2,
                    displayUrl = "192.168.1.12:3777",
                    supportsHome = true,
                    memoryReachable = true,
                    connected = true,
                    penTarget = "env-mbp-hub",
                    platform = "macos",
                ),
                SettingsEnvironment(
                    id = "env-mac-studio",
                    label = "mac-studio",
                    kind = SettingsEnvironmentKind.GOAT2,
                    displayUrl = "relay.goat.si",
                    supportsHome = true,
                    memoryReachable = true,
                    connected = true,
                    penTarget = "env-mac-studio",
                    platform = "macos",
                ),
                SettingsEnvironment(
                    id = "env-lidge",
                    label = "lidge",
                    kind = SettingsEnvironmentKind.GOAT2,
                    displayUrl = "relay.goat.si",
                    supportsHome = true,
                    memoryReachable = false,
                    connected = false,
                    penTarget = "env-lidge",
                    platform = "linux",
                ),
            )
            val liveMachines = listOf(
                SettingsMachine(
                    id = "env-mbp-hub",
                    label = "mbp-hub",
                    isHub = true,
                    online = true,
                    displayUrl = "192.168.1.12:3777",
                    enabled = true,
                    connectionState = "connected",
                ),
                SettingsMachine(
                    id = "env-mac-studio",
                    label = "mac-studio",
                    isHub = false,
                    online = true,
                    displayUrl = "relay.goat.si",
                    enabled = true,
                    connectionState = "connected",
                ),
                SettingsMachine(
                    id = "env-lidge",
                    label = "lidge",
                    isHub = false,
                    online = false,
                    displayUrl = "relay.goat.si",
                    enabled = true,
                    connectionState = "offline",
                ),
            )
            val pairedAfter = base.copy(
                environments = liveEnvs,
                machines = liveMachines,
                hubInputs = SettingsHubInputs(pairedCount = 3, fleetCount = 25),
                notifications = SettingsNotificationPrefs(
                    botAlertsOnDevice = true,
                    permission = SettingsNotificationPermission.ENABLED,
                ),
            )

            for (dark in listOf(false, true)) {
                capture("before-settings-hub", dark) {
                    val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(staleBefore)).also { it.load() }
                    SettingsHubScreen(viewModel = vm, actions = actions)
                }
                capture("before-paired-hosts", dark) {
                    val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(staleBefore)).also { it.load() }
                    SettingsSubScreen(viewModel = vm, route = SettingsRoute.PAIRED_HOSTS, actions = actions)
                }
                capture("after-settings-hub", dark) {
                    val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(pairedAfter)).also { it.load() }
                    SettingsHubScreen(viewModel = vm, actions = actions)
                }
                capture("after-paired-hosts", dark) {
                    val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(pairedAfter)).also { it.load() }
                    SettingsSubScreen(viewModel = vm, route = SettingsRoute.PAIRED_HOSTS, actions = actions)
                }
            }
            assertEquals(8, written.size)
            assertTrue(written.all { it.length() > 0 })
        } finally {
            Locale.setDefault(prevLocale)
        }
    }

    private fun capture(name: String, dark: Boolean, content: @Composable () -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).create()
        val activity = controller.get()
        activity.setContent {
            GoatNativeTheme(darkTheme = dark) {
                Surface(color = GoatTheme.colors.screen, modifier = Modifier.fillMaxSize()) { content() }
            }
        }
        controller.start().resume().visible()
        val ui = ComposeWindowDriver()
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        ui.settle()
        val metrics = Resources.getSystem().displayMetrics
        val file = File(outputDir, "headless-$name-${if (dark) "dark" else "light"}.png")
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
        written += file
        controller.pause().stop().destroy()
    }
}
