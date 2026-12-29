package si.goat.mobile

import android.app.Application
import android.content.Context
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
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
import si.goat.mobile.features.settings.provideraccounts.ASIDE_SETUP_GUIDANCE_ENGLISH
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthClientRegistry
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthWireCodec
import si.goat.mobile.features.settings.provideraccounts.SettingsProviderAccountsScreen
import si.goat.mobile.features.settings.provideraccounts.distinctAsideProbeMessage
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerProviderModelSource
import si.goat.mobile.features.threads.ComposerProviderSourceResolver
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PickerModelStage
import si.goat.mobile.features.threads.detail.activeProviderSource
import si.goat.mobile.features.threads.detail.activeProviderSources
import si.goat.mobile.features.threads.detail.isSourceUnavailable
import si.goat.mobile.features.threads.detail.selectProviderSource
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w390dp-h844dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AsideUxParityTest {
    @After
    fun tearDown() = ProviderAuthClientRegistry.resetForTesting()

    private fun sampleSources() = listOf(
        ComposerProviderModelSource(id = "opencodex", label = "OpenCodex", remainingPercent = 82, available = true),
        ComposerProviderModelSource(id = "aside-free", label = "Aside Free", remainingPercent = 100, available = true),
        ComposerProviderModelSource(id = "claude", label = "Claude", status = "expired", available = false),
    )

    private fun sampleAsideModels(sources: List<ComposerProviderModelSource> = sampleSources()) = listOf(
        ComposerModelOption(
            id = "opencodex/gpt-5.4",
            label = "GPT-5.4",
            provider = "Aside",
            efforts = listOf("Low", "Medium", "High"),
            modes = listOf("Standard", "Fast"),
            providerInstanceId = "aside",
            subtitle = "OpenCodex",
            subProvider = "OpenCodex",
            providerSources = sources,
            providerDriver = "aside",
        ),
        ComposerModelOption(
            id = "aside/normal",
            label = "Aside Normal",
            provider = "Aside",
            efforts = listOf("Low", "High"),
            modes = listOf("Standard"),
            providerInstanceId = "aside",
            subtitle = "Aside Free",
            subProvider = "Aside Free",
            providerSources = sources,
            providerDriver = "aside",
        ),
        ComposerModelOption(
            id = "claude/sonnet-4-6",
            label = "Claude Sonnet 4.6",
            provider = "Aside",
            efforts = listOf("High"),
            modes = listOf("Standard"),
            providerInstanceId = "aside",
            subtitle = "Claude",
            subProvider = "Claude",
            providerSources = sources,
            providerDriver = "aside",
        ),
    )

    @Test
    fun modelPickerFiltersByProviderSourceSearchesAcrossAllAndBlocksUnavailableSource() {
        val models = sampleAsideModels()
        var picker = ModelPickerState.open(
            ComposerSelection(modelId = "opencodex/gpt-5.4", modelLabel = "GPT-5.4", providerInstanceId = "aside"),
        ).openModelList()

        assertEquals(3, picker.activeProviderSources(models).size)
        assertEquals("opencodex", picker.activeProviderSource(models)?.id)
        assertEquals(listOf("opencodex/gpt-5.4"), picker.visibleModels(models).map { it.id })

        picker = picker.selectProviderSource("aside", sampleSources()[1])
        assertEquals("aside-free", picker.activeProviderSource(models)?.id)
        assertEquals(listOf("aside/normal"), picker.visibleModels(models).map { it.id })

        // Cross-source search finds models across all Aside sources
        val searching = picker.updateQuery("claude")
        assertEquals(listOf("claude/sonnet-4-6"), searching.visibleModels(models).map { it.id })
        assertTrue(searching.isSourceUnavailable(models[2]))

        // Choosing a model from an unavailable source is rejected
        val rejected = searching.chooseModel(models[2])
        assertEquals("opencodex/gpt-5.4", rejected.draft.modelId)

        assertEquals("aside", ComposerProviderSourceResolver.brandDriver(sampleSources()[1]))
        assertEquals("codex", ComposerProviderSourceResolver.brandDriver(sampleSources()[0]))
    }

    @Test
    fun emptyEffortWithDefaultHighAlignsTitleDefaultFlagAndSliderPosition() {
        val model = sampleAsideModels().first().copy(defaultEffort = "High")
        val state = ModelPickerState.open(
            ComposerSelection(
                modelId = model.id,
                modelLabel = model.label,
                effort = "",
                providerInstanceId = model.providerInstanceId,
            ),
        )
        assertEquals("High", state.effortTitle(model))
        assertEquals("High", state.displayedEffort(model))
        assertTrue(state.isDefaultEffort(model))
        assertEquals(2, ModelPickerState.effortSteps(model).indexOf(state.displayedEffort(model)))

        val persistent = state.copy(draft = state.draft.copy(effort = "Persistent"))
        assertEquals("", persistent.displayedEffort(model))
        assertEquals("Persistent", persistent.effortTitle(model))
        assertFalse(persistent.isDefaultEffort(model))
    }

    @Test
    fun parsesShareActiveThreadMcpForAsideOnlyAndDeduplicatesGuidanceCopy() {
        val frame = JSONObject(
            """{"type":"providers","providers":[{"instanceId":"aside","driver":"aside","enabled":true,"shareActiveThreadMcp":true,"probe":{"installed":true,"status":"ready","auth":{"status":"authenticated"}}},{"instanceId":"aside-off","driver":"aside","enabled":true,"probe":{"installed":true,"status":"warning","auth":{"status":"unauthenticated"}}},{"instanceId":"codex","driver":"codex","enabled":true,"shareActiveThreadMcp":true,"probe":{"installed":true,"status":"ready","auth":{"status":"authenticated"}}}]}""",
        )
        val parsed = ProviderAuthWireCodec.parseProvidersFrame(frame).orEmpty()
        assertEquals(3, parsed.size)
        assertTrue(parsed[0].shareActiveThreadMcp)
        assertFalse(parsed[1].shareActiveThreadMcp)
        assertFalse(parsed[2].shareActiveThreadMcp)

        assertEquals(null, distinctAsideProbeMessage(ASIDE_SETUP_GUIDANCE_ENGLISH, ASIDE_SETUP_GUIDANCE_ENGLISH))
        assertEquals(null, distinctAsideProbeMessage("  ${ASIDE_SETUP_GUIDANCE_ENGLISH.uppercase()}  ", ASIDE_SETUP_GUIDANCE_ENGLISH))
        assertEquals(
            null,
            distinctAsideProbeMessage(
                ASIDE_SETUP_GUIDANCE_ENGLISH,
                "Aside CLI 로그인(aside login) 또는 데스크톱 설정의 Remote Control API 토큰을 사용합니다.",
            ),
        )
        assertEquals(null, distinctAsideProbeMessage("   ", ASIDE_SETUP_GUIDANCE_ENGLISH))
        assertEquals(
            "Aside CLI not found on PATH.",
            distinctAsideProbeMessage("  Aside CLI not found on PATH.  ", ASIDE_SETUP_GUIDANCE_ENGLISH),
        )
    }

    @Test
    fun rendersAsideSettingsAndModelPickerInLightAndDark() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            alertContext = ApplicationProvider.getApplicationContext<Context>(),
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac Studio","hello":{"capabilities":["provider_auth"]}}""")
        val providersJson = """{"type":"providers","providers":[{"instanceId":"aside","driver":"aside","enabled":true,"shareActiveThreadMcp":true,"setup":{"canAuthenticate":false,"documentationUrl":"https://aside.com/docs"},"probe":{"installed":true,"status":"warning","message":"Uses your Aside CLI sign-in (aside login) or a Remote Control API token in desktop Settings.","auth":{"status":"unauthenticated"},"providerSources":[{"id":"opencodex","label":"OpenCodex","remainingPercent":82,"available":true},{"id":"aside-free","label":"Aside Free","remainingPercent":100,"available":true},{"id":"claude","label":"Claude","status":"expired","available":false}],"models":[{"slug":"opencodex/gpt-5.4","name":"GPT-5.4","subProvider":"OpenCodex"},{"slug":"aside/normal","name":"Aside Normal","subProvider":"Aside Free"}]}},{"instanceId":"codex","driver":"codex","enabled":true,"setup":{"canAuthenticate":true},"probe":{"installed":true,"status":"ready","auth":{"status":"authenticated"}}}]}"""
        bridge.emitInboundFrame("env-1", "sock-1", providersJson)
        runCurrent()

        val pickerProvidersJson = """{"type":"providers","providers":[{"instanceId":"aside","driver":"aside","enabled":true,"shareActiveThreadMcp":true,"setup":{"canAuthenticate":false},"probe":{"installed":true,"status":"ready","auth":{"status":"authenticated"},"providerSources":[{"id":"opencodex","label":"OpenCodex","remainingPercent":82,"available":true},{"id":"aside-free","label":"Aside Free","remainingPercent":100,"available":true},{"id":"claude","label":"Claude","status":"expired","available":false}],"models":[{"slug":"opencodex/gpt-5.4","name":"GPT-5.4","subProvider":"OpenCodex","capabilities":{"optionDescriptors":[{"id":"reasoningEffort","label":"Reasoning effort","kind":"select","role":"reasoning","options":[{"id":"low","label":"Low"},{"id":"medium","label":"Medium"},{"id":"high","label":"High","isDefault":true}]}]}},{"slug":"opencodex/gpt-5.4-mini","name":"GPT-5.4 Mini","subProvider":"OpenCodex"},{"slug":"aside/normal","name":"Aside Normal","subProvider":"Aside Free"}]}},{"instanceId":"codex","driver":"codex","enabled":true,"setup":{"canAuthenticate":true},"probe":{"installed":true,"status":"ready","auth":{"status":"authenticated"},"models":[{"slug":"gpt-6-3-astra","name":"GPT-6.3 Astra"}]}}]}"""
        val catalog = LiveGoatCoreClientUsageAndCatalog(clockMs = { 0L })
        catalog.handleProvidersFrame("env-1", JSONObject(pickerProvidersJson))
        val models = catalog.availableModels("env-1")
        assertEquals(4, models.size)
        assertEquals(3, models.first().providerSources.size)

        for (dark in listOf(false, true)) {
            val suffix = if (dark) "dark" else "light"
            val vm = SettingsSuiteViewModel(live.settingsSuite)
            val settings = Beta25TestScreen {
                GoatNativeTheme(darkTheme = dark) {
                    Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.screen) {
                        SettingsProviderAccountsScreen(vm, SettingsSuiteUiState())
                    }
                }
            }
            try {
                val renderedTexts = settings.texts()
                // Deduplicated: guidance appears exactly once even when probe.message carries the same text.
                assertEquals(renderedTexts.toString(), 1, renderedTexts.count { it == ASIDE_SETUP_GUIDANCE_ENGLISH })
                assertTrue(renderedTexts.toString(), settings.has("Share active GOAT thread"))
                assertTrue(renderedTexts.toString(), settings.has("On"))
                assertTrue(
                    renderedTexts.toString(),
                    renderedTexts.any { it.contains("Change this in GOAT desktop Settings.") },
                )
                settings.save("headless-android-aside-settings-$suffix")
            } finally {
                settings.close()
            }

            val pickerState = ModelPickerState.open(
                ComposerSelection(modelId = "opencodex/gpt-5.4", modelLabel = "GPT-5.4", providerInstanceId = "aside"),
            ).openModelList()
            val committedEfforts = mutableListOf<String>()
            val picker = Beta25TestScreen {
                GoatNativeTheme(darkTheme = dark) {
                    Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.screen) {
                        PickerModelStage(
                            models = models,
                            picker = pickerState,
                            onSelectTab = {},
                            onSelectAccount = {},
                            onSelectProviderSource = { _, _ -> },
                            onQueryChange = {},
                            onBack = {},
                            onChoose = {},
                            onEffort = { committedEfforts += it },
                            onMode = {},
                            onRuntimeMode = {},
                            onTogglePersistent = {},
                            onToggleShowLegacy = {},
                            onToggleManageHidden = {},
                            onToggleHidden = {},
                            onToggleFavorite = {},
                        )
                    }
                }
            }
            try {
                assertTrue(picker.texts().toString(), picker.has("OpenCodex"))
                assertTrue(picker.texts().toString(), picker.has("82%"))
                assertTrue(picker.texts().toString(), picker.has("GPT-5.4"))
                // Regression check: empty effort + default High aligns slider to index 2 ("High"), not far left (0).
                assertEquals(2f, picker.progressOf("Effort"))
                assertEquals("High", picker.stateDescriptionOf("Effort"))
                picker.save("headless-android-aside-model-picker-$suffix")
                // Committing the displayed fallback step still invokes onEffort (matching iOS isSliderOnFallback).
                assertTrue(picker.setProgress("Effort", 2f))
                assertEquals(listOf("High"), committedEfforts)
            } finally {
                picker.close()
            }
        }
    }
}
