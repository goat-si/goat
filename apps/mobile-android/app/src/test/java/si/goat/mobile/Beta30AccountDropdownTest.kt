package si.goat.mobile

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PickerModelStage
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog

/** An email address used as the name of an account is masked. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = Application::class)
class Beta30AccountDropdownTest {

    private fun provider(id: String, driver: String, name: String, email: String? = null, accent: String? = null, vararg models: String): JSONObject =
        JSONObject().put("instanceId", id).put("driver", driver).put("enabled", true).put("displayName", name).apply {
            accent?.let { put("accentColor", it) }
            put(
                "probe",
                JSONObject().put("installed", true).put("status", "ready")
                    .put("auth", JSONObject().put("status", "authenticated").apply { email?.let { put("email", it) } })
                    .put("models", JSONArray().apply { models.forEach { put(JSONObject().put("slug", it).put("name", it.uppercase())) } }),
            )
        }

    private fun catalog(vararg providers: JSONObject): List<ComposerModelOption> = LiveGoatCoreClientUsageAndCatalog { 0L }
        .apply { handleProvidersFrame("env-1", JSONObject().put("type", "providers").put("providers", JSONArray(providers.toList()))) }
        .availableModels("env-1")

    private val main = provider("antigravity", "antigravity", "Antigravity", "jun@example.com", null, "gemini-pro", "gemini-flash")

    private fun List<ComposerModelOption>.of(id: String) = first { it.providerInstanceId == id }

    private fun select(option: ComposerModelOption) =
        ComposerSelection(modelId = option.id, modelLabel = option.label, providerInstanceId = option.providerInstanceId)

    private fun stage(models: List<ComposerModelOption>, start: ModelPickerState, check: Beta25TestScreen.(() -> ModelPickerState) -> Unit) {
        var state by mutableStateOf(start)
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                PickerModelStage(
                    models = models, picker = state, onSelectTab = { state = state.selectTab(it) },
                    onSelectAccount = { state = state.selectAccount(it) },
                    onQueryChange = { state = state.updateQuery(it) },
                    onBack = {}, onChoose = { state = state.chooseModel(it) }, onEffort = {}, onMode = {}, onRuntimeMode = {}, onTogglePersistent = {},
                    onToggleShowLegacy = {}, onToggleManageHidden = {}, onToggleHidden = {}, onToggleFavorite = {},
                )
            }
        }
        try { screen.check { state } } finally { screen.close() }
    }

    @Test
    fun anAddressUsedAsANameIsMasked() {
        val models = catalog(main, provider("second", "antigravity", "team@example.com", "team@example.com", null, "gemini-pro"))
        stage(models, ModelPickerState.open(select(models.of("second"))).openModelList()) {
            click("t•••@example.com")
            assertFalse(texts().toString(), texts().any { "team@example.com" in it } || has("Search team@example.com models") || has("Antigravity, team@example.com"))
        }
    }
}
