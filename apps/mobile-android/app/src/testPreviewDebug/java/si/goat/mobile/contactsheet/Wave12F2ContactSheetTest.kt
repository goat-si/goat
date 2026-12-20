package si.goat.mobile.contactsheet

import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.settings.about.AssetLicenseManifestSource
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.diagnostics.SettingsCrashLogSnapshot
import si.goat.mobile.features.settings.diagnostics.SettingsCrashRecord
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsScreen
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsViewModel
import si.goat.mobile.features.settings.machines.SettingsEnvironmentDetailScreen
import si.goat.mobile.features.settings.machines.SettingsHubScreen
import si.goat.mobile.features.settings.about.SettingsLegalScreen
import si.goat.mobile.features.settings.about.SettingsLicenseCatalog
import si.goat.mobile.features.settings.about.SettingsLicenseScreen
import si.goat.mobile.features.settings.about.SettingsOpenSourceLicensesScreen
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskBranchScreen
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskModelScreen
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskNewScreen
import si.goat.mobile.features.settings.pages.SettingsSubScreen
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.scheduledtasks.rememberScheduledTaskEditorViewModel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Headless Light and Dark renders of the screens and states the Wave 12F follow-up added or changed outside
 * the generic page renderer (Settings list with its Back, Diagnostics, Legal, environment detail, scheduled
 * task editor and pickers, licenses and a notice, empty Machines, GOAT Bot empty chat, Home sheet and composer menu). The generic
 * pages render in Wave12FHeadlessEvidenceRenderTest. Images land in build/outputs/w12f2-evidence/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h1500dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Wave12F2ContactSheetTest {
    private val outputDir = File("build/outputs/w12f2-evidence")
    private val written = mutableListOf<File>()
    private val actions = SettingsActions(canOpen = { true }, open = {}, back = {})

    @Test
    fun everyFollowUpScreenRendersInLightAndDark() {
        outputDir.deleteRecursively()
        for (dark in listOf(false, true)) {
            capture("settings-list", dark) { SettingsHubScreen(viewModel = settingsViewModel(), actions = actions) }
            capture("machines-empty", dark) {
                val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(SettingsSuiteFixtures.snapshot().copy(environments = emptyList())))
                SettingsSubScreen(viewModel = vm, route = SettingsRoute.PAIRED_HOSTS, actions = actions)
            }
            capture("diagnostics-no-crashes", dark) {
                SettingsDiagnosticsScreen(SettingsDiagnosticsViewModel(crashes = { SettingsCrashLogSnapshot() }), actions)
            }
            capture("diagnostics-crash-records", dark) {
                val record = SettingsCrashRecord(
                    timestampMillis = 1_766_102_400_000L,
                    timestampLabel = "Dec 19, 2026, 9:00 AM",
                    description = "java.lang.IllegalStateException: Settings snapshot missing",
                    detail = "App crashed: java.lang.IllegalStateException: Settings snapshot missing",
                )
                SettingsDiagnosticsScreen(SettingsDiagnosticsViewModel(crashes = { SettingsCrashLogSnapshot(records = listOf(record)) }), actions)
            }
            capture("diagnostics-unavailable", dark) {
                SettingsDiagnosticsScreen(SettingsDiagnosticsViewModel(crashes = null), actions)
            }
            capture("legal", dark) { SettingsLegalScreen(actions = actions) }
            capture("licenses", dark) {
                val context = LocalContext.current
                SettingsOpenSourceLicensesScreen(manifestSource = AssetLicenseManifestSource(context), actions = actions)
            }
            capture("license-notice", dark) {
                val context = LocalContext.current
                SettingsLicenseScreen(
                    entryKey = SettingsLicenseCatalog.entryKey("package", "org.jetbrains.kotlin:kotlin-stdlib", "2.0.21"),
                    manifestSource = AssetLicenseManifestSource(context),
                    actions = actions,
                )
            }
            capture("environment-detail", dark) {
                SettingsEnvironmentDetailScreen(environmentId = "env-studio", coreClient = PreviewGoatCoreClient(), actions = actions)
            }
            capture("scheduled-task-new", dark) { SettingsScheduledTaskNewScreen(coreClient = PreviewGoatCoreClient(), actions = actions) }
            capture("scheduled-task-branch", dark) {
                val client = PreviewGoatCoreClient()
                val vm = rememberScheduledTaskEditorViewModel(client)
                LaunchedEffect(vm) { vm.openNew() }
                SettingsScheduledTaskBranchScreen(coreClient = client, actions = actions)
            }
            capture("scheduled-task-model", dark) {
                val client = PreviewGoatCoreClient()
                val vm = rememberScheduledTaskEditorViewModel(client)
                LaunchedEffect(vm) { vm.openNew() }
                SettingsScheduledTaskModelScreen(coreClient = client, actions = actions)
            }
            capture("goatbot-empty-chat", dark) {
                GoatBotChatScreen(viewModel = botViewModel(empty = true), onBack = {}, onOpenArtifact = null)
            }
            capture("goatbot-home-sheet", dark, after = { ui, _ -> ui.click(GoatBotFullFixtures.BOT_NAME) }) {
                GoatBotChatScreen(viewModel = botViewModel(empty = false), onBack = {}, onOpenArtifact = null)
            }
            capture("goatbot-composer-menu", dark, after = { ui, _ -> ui.click("Add to message") }) {
                GoatBotChatScreen(viewModel = botViewModel(empty = false), onBack = {}, onOpenArtifact = null)
            }
        }
        assertTrue(written.size == 30 && written.all { it.length() > 0 })
    }

    private fun settingsViewModel() = SettingsSuiteViewModel(PreviewSettingsSuiteService()).also { it.load() }

    private fun botViewModel(empty: Boolean): GoatBotFullViewModel {
        val now = 1_766_102_400_000L
        val snapshot = GoatBotFullFixtures.snapshot(now).let { if (empty) it.copy(entries = emptyList()) else it }
        return GoatBotFullViewModel(
            service = PreviewGoatBotFullService(initial = snapshot, clock = { now }),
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
        val file = File(outputDir, "headless-w12f2-$name-${if (dark) "dark" else "light"}.png")
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
        written += file
        controller.pause().stop().destroy()
    }
}
