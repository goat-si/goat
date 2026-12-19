package si.goat.mobile.contactsheet

import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import java.io.File
import kotlinx.coroutines.awaitCancellation
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.goatbotfull.GoatBotChatScreen
import si.goat.mobile.features.goatbotfull.GoatBotFullFixtures
import si.goat.mobile.features.goatbotfull.GoatBotFullViewModel
import si.goat.mobile.features.goatbotfull.PreviewGoatBotFullService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settingssuite.PreviewSettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsActions
import si.goat.mobile.features.settingssuite.SettingsHubScreen
import si.goat.mobile.features.settingssuite.SettingsRoute
import si.goat.mobile.features.settingssuite.SettingsSubScreen
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsSuiteSnapshot
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModel
import si.goat.mobile.features.settingssuite.UnconfiguredSettingsSuiteService
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Headless Light and Dark renders of the screens and states the pass-7 follow-up changed: the Settings list with
 * its app-bar search closed and open and the scope menu, a page while loading and after a failed load, Machines,
 * Archived threads, Language, and the GOAT Bot Home sheet. Images land in build/outputs/w12f3-evidence/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h1500dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Wave12F3ContactSheetTest {
    private val outputDir = File("build/outputs/w12f3-evidence")
    private val written = mutableListOf<File>()
    private val actions = SettingsActions(canOpen = { true }, open = {}, back = {})

    private class NeverLoads(private val delegate: SettingsSuiteService = PreviewSettingsSuiteService()) : SettingsSuiteService by delegate {
        override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> = awaitCancellation()
    }

    @Test
    fun everyPass7ScreenRendersInLightAndDark() {
        outputDir.deleteRecursively()
        for (dark in listOf(false, true)) {
            capture("settings-list", dark) { SettingsHubScreen(viewModel = preview(), actions = actions) }
            capture("settings-search-open", dark, after = { ui, _ -> ui.click("Search settings") }) {
                SettingsHubScreen(viewModel = preview(), actions = actions)
            }
            capture("settings-scope-menu", dark, after = { ui, _ -> ui.click("Filter settings environments and projects") }) {
                SettingsHubScreen(viewModel = preview(), actions = actions)
            }
            capture("page-loading", dark) {
                SettingsSubScreen(viewModel = SettingsSuiteViewModel(NeverLoads()), route = SettingsRoute.NOTIFICATIONS, actions = actions)
            }
            capture("page-load-failed", dark) {
                SettingsSubScreen(viewModel = SettingsSuiteViewModel(UnconfiguredSettingsSuiteService()), route = SettingsRoute.NOTIFICATIONS, actions = actions)
            }
            capture("machines", dark) { SettingsSubScreen(viewModel = preview(), route = SettingsRoute.PAIRED_HOSTS, actions = actions) }
            capture("archived-threads", dark) { SettingsSubScreen(viewModel = preview(), route = SettingsRoute.ARCHIVED_THREADS, actions = actions) }
            capture("language", dark) { SettingsSubScreen(viewModel = preview(), route = SettingsRoute.LANGUAGE, actions = actions) }
            capture("goatbot-home", dark, after = { ui, _ -> ui.click(GoatBotFullFixtures.BOT_NAME) }) {
                GoatBotChatScreen(viewModel = botViewModel(), onBack = {}, onOpenArtifact = null)
            }
        }
        assertTrue(written.size == 18 && written.all { it.length() > 0 })
    }

    private fun preview() = SettingsSuiteViewModel(PreviewSettingsSuiteService()).also { it.load() }

    private fun botViewModel(): GoatBotFullViewModel {
        val now = 1_766_102_400_000L
        return GoatBotFullViewModel(
            service = PreviewGoatBotFullService(initial = GoatBotFullFixtures.snapshot(now), clock = { now }),
            clock = { now },
            zone = java.time.ZoneId.of("UTC"),
            locale = java.util.Locale.US,
        ).also { it.load() }
    }

    private fun capture(
        name: String,
        dark: Boolean,
        after: (ComposeWindowDriver, ComponentActivity) -> Unit = { _, _ -> },
        content: @Composable () -> Unit,
    ) {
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
        after(ui, activity)
        ui.settle()
        val metrics = Resources.getSystem().displayMetrics
        val file = File(outputDir, "headless-w12f3-$name-${if (dark) "dark" else "light"}.png")
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
        written += file
        controller.pause().stop().destroy()
    }
}
