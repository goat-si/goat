package si.goat.mobile

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ModelPickerProviderTab
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PickerModelStage
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog

/** AND-B30-L1: a provider has one tab in the model picker, and one menu in the card switches between its accounts. */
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
    private val work = provider("work", "antigravity", "work", "team@example.com", "#FF8800", "gemini-pro", "gemini-ultra")
    private val claude = provider("claudeAgent", "claudeAgent", "Claude", "solo@example.com", null, "opus")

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
    fun twoAccountsOfOneProviderShareOneDockTab() {
        val models = catalog(main, work, claude)
        val tabs = ModelPickerState.dockTabs(models)
        assertEquals(ModelPickerProviderTab.Favorites, tabs.first())
        assertEquals(listOf("Antigravity", "Claude"), tabs.filterIsInstance<ModelPickerProviderTab.Provider>().map { it.name })
    }

    @Test
    fun theCardHasOneAccountMenuThatSwitchesTheModels() {
        val models = catalog(main, work, claude)
        stage(models, ModelPickerState.open(select(models.of("work"))).openModelList()) {
            assertFalse("no row of account chips", has("Use account Antigravity") || has("Use account work"))
            assertEquals("one tab for the provider", 1, texts().count { it == "Antigravity" })
            assertTrue(texts().toString(), has("work · t•••@example.com"))
            assertTrue("the tab also says which account it lists", has("Antigravity, work"))
            assertTrue(has("GEMINI-ULTRA") && !has("GEMINI-FLASH"))
            click("work · t•••@example.com")
            click("j•••@example.com")
            assertTrue(texts().toString(), has("Antigravity · j•••@example.com"))
            assertTrue("the list follows at once", has("GEMINI-FLASH") && !has("GEMINI-ULTRA"))
            assertFalse("the menu closed", has("t•••@example.com"))
            assertFalse("the tab follows", has("Antigravity, work"))
        }
    }

    @Test
    fun aProviderWithOneAccountHasNoMenu() {
        val models = catalog(main, work, claude)
        stage(models, ModelPickerState.open(select(models.of("claudeAgent"))).openModelList()) {
            assertEquals("the tab only", 1, texts().count { "Claude" in it && "•••" !in it && "Search" !in it })
            assertFalse(texts().toString(), texts().any { "•••" in it })
        }
    }

    @Test
    fun theMenuMarksTheListedAccountOnceAndOnlyLooks() {
        val models = catalog(main, work, claude)
        val start = ModelPickerState.open(select(models.of("work"))).openModelList()
        stage(models, start) { state ->
            click("work · t•••@example.com")
            assertEquals(listOf("t•••@example.com"), chosenRows().filter { "•••" in it })
            click("j•••@example.com")
            assertEquals("a look at another account sends nothing", null, state().committedSelection())
            click("Claude")
            click("Antigravity")
            assertTrue("the tab remembers the account", has("Antigravity · j•••@example.com"))
        }
        assertEquals("the next visit starts at the model in use", "work", start.selectAccount(models.of("antigravity")).back()!!.openModelList().activeAccount(models, "antigravity")?.providerInstanceId)
    }

    @Test
    fun anAccountThatComesOrGoesKeepsTheProviderTab() {
        val both = catalog(main, work, claude)
        val state = ModelPickerState.open(select(both.of("claudeAgent"))).openModelList().selectAccount(both.of("work"))
        assertEquals(listOf("gemini-pro", "gemini-ultra"), state.visibleModels(both).map { it.id })
        val alone = catalog(main, claude)
        assertEquals(ModelPickerProviderTab.Provider("antigravity", "Antigravity"), state.activeTab(alone))
        assertEquals(listOf("gemini-pro", "gemini-flash"), state.visibleModels(alone).map { it.id })
        val onlyWork = catalog(work, claude)
        assertEquals("a provider with one account goes by its name", "work", ModelPickerState.dockTabs(onlyWork).filterIsInstance<ModelPickerProviderTab.Provider>().first().name)
        assertEquals("work", state.activeAccount(onlyWork, "antigravity")?.providerInstanceId)
    }

    @Test
    fun aTabOpensOnAnAccountThatCanRunAModel() {
        val models = catalog(main, work, claude).map { if (it.providerInstanceId == "antigravity") it.copy(isUnavailable = true) else it }
        val state = ModelPickerState.open(select(models.of("claudeAgent"))).openModelList()
        assertEquals("work", state.activeAccount(models, "antigravity")?.providerInstanceId)
        assertEquals("the default account comes first when both can", "antigravity", state.activeAccount(catalog(work, main, claude), "antigravity")?.providerInstanceId)
    }

    @Test
    fun aSelectedAccountWithoutModelsFallsBackToItsSibling() {
        val models = catalog(main, claude)
        val gone = ComposerSelection(modelId = "gemini-pro", modelLabel = "Gemini", providerInstanceId = "work")
        val state = ModelPickerState.open(gone).openModelList()
        assertTrue(state.visibleModels(models).isNotEmpty())
        assertTrue("nothing is marked as chosen", state.visibleModels(models).none { ModelPickerState.rowMarking(it, gone).selectedFill })
    }

    @Test
    fun theTabShowsTheColourOfTheAccountItLists() {
        val models = catalog(main, work, claude)
        val state = ModelPickerState.open(select(models.of("work"))).openModelList()
        assertEquals("#FF8800", state.activeAccount(models, "antigravity")?.providerAccentColor)
        assertEquals("the first account has no dot", null, state.selectAccount(models.of("antigravity")).activeAccount(models, "antigravity")?.providerAccentColor)
    }

    @Test
    fun anAccountWhoseSiblingListsNoModelsIsNamedAndCannotBeSwitched() {
        val models = catalog(provider("antigravity", "antigravity", "Antigravity", "jun@example.com"), work, claude)
        stage(models, ModelPickerState.open(select(models.of("work"))).openModelList()) {
            assertTrue("the provider keeps its tab", has("Antigravity, work"))
            assertTrue(texts().toString(), has("work · t•••@example.com") && has("Search work models"))
            assertTrue("there is nothing to open", runCatching { click("work · t•••@example.com") }.isFailure)
        }
    }

    @Test
    fun anAddressUsedAsANameIsMasked() {
        val models = catalog(main, provider("second", "antigravity", "team@example.com", "team@example.com", null, "gemini-pro"))
        stage(models, ModelPickerState.open(select(models.of("second"))).openModelList()) {
            click("t•••@example.com")
            assertFalse(texts().toString(), texts().any { "team@example.com" in it } || has("Search team@example.com models") || has("Antigravity, team@example.com"))
        }
    }

    @Test
    fun registryAgentsKeepATabEach() {
        val agents = catalog(
            provider("acpRegistry_kiro", "acpRegistry", "Kiro", null, null, "auto"),
            provider("acpRegistry_goose", "acpRegistry", "Goose", null, null, "auto"),
        )
        assertEquals(listOf("Kiro", "Goose"), ModelPickerState.dockTabs(agents).filterIsInstance<ModelPickerProviderTab.Provider>().map { it.name })
    }
}
