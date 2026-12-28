package si.goat.mobile

import android.app.Application
import android.content.Context
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertTrue
import org.junit.After
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.provideraccounts.ProviderAccountDialogs
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthController
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthClientRegistry
import si.goat.mobile.features.settings.provideraccounts.SettingsProviderAccountsScreen
import si.goat.mobile.features.settings.provideraccounts.providerAuthClient
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PickerModelStage

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w390dp-h844dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AutoNameHeadlessRenderTest {
    @After
    fun tearDown() = ProviderAuthClientRegistry.resetForTesting()

    @Test
    fun screensInLightAndDark() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            alertContext = ApplicationProvider.getApplicationContext<Context>(),
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac","hello":{"capabilities":["provider_auth"]}}""")
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"providers","providers":[{"instanceId":"codex","driver":"codex","enabled":true,"accountName":"j•••@example.com","setup":{"canAuthenticate":true},"probe":{"installed":true,"status":"ready","auth":{"status":"authenticated"}}},{"instanceId":"codex-2","driver":"codex","enabled":true,"accountName":"Team Pro","setup":{"canAuthenticate":true},"probe":{"installed":true,"status":"ready","auth":{"status":"authenticated"}}}]}""")
        runCurrent()
        val auth = ProviderAuthController(checkNotNull(live.providerAuthClient()), backgroundScope)
        val model = ComposerModelOption("model", "Model", "Team Pro", emptyList(), emptyList(), providerInstanceId = "codex-2", providerDriver = "codex", providerHasSiblings = true)
        val other = model.copy(provider = "j•••@example.com", providerInstanceId = "codex")
        for (dark in listOf(false, true)) {
            val suffix = if (dark) "dark" else "light"
            auth.accounts.openAdd("env-1", "Mac", "codex")
            val dialog = Beta25TestScreen {
                GoatNativeTheme(darkTheme = dark) {
                    Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.screen) {
                        val state by auth.accounts.uiState.collectAsState()
                        ProviderAccountDialogs(state, auth.accounts)
                    }
                }
            }
            try {
                assertTrue(dialog.isEnabled("Add account"))
                dialog.save("headless-add-$suffix")
            } finally { dialog.close(); auth.accounts.dismissEditor() }
            val vm = SettingsSuiteViewModel(live.settingsSuite)
            val list = Beta25TestScreen { GoatNativeTheme(darkTheme = dark) { Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.screen) { SettingsProviderAccountsScreen(vm, SettingsSuiteUiState()) } } }
            try {
                assertTrue(list.texts().toString(), list.has("Team Pro"))
                list.save("headless-accounts-$suffix")
            } finally { list.close() }
            val pickerState = ModelPickerState.open(ComposerSelection(modelId = model.id, modelLabel = model.label, providerInstanceId = model.providerInstanceId)).openModelList()
            val picker = Beta25TestScreen {
                GoatNativeTheme(darkTheme = dark) {
                    Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.screen) {
                        PickerModelStage(
                            models = listOf(other, model), picker = pickerState, onSelectTab = {}, onSelectAccount = {}, onQueryChange = {},
                            onBack = {}, onChoose = {}, onEffort = {}, onMode = {}, onRuntimeMode = {}, onTogglePersistent = {},
                            onToggleShowLegacy = {}, onToggleManageHidden = {}, onToggleHidden = {}, onToggleFavorite = {},
                        )
                    }
                }
            }
            try {
                assertTrue(picker.has("Team Pro"))
                picker.save("headless-model-account-$suffix")
            } finally { picker.close() }
        }
    }
}
