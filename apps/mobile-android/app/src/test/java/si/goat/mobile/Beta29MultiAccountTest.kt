package si.goat.mobile

import android.app.Application
import android.content.Context
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.BotTargetRoute
import si.goat.mobile.features.bots.LiveGoatBotModelSelection
import si.goat.mobile.features.bots.parseLiveBotProfile
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.PROVIDER_ACCOUNT_COLORS
import si.goat.mobile.features.threads.accountIn
import si.goat.mobile.features.threads.accountOf
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.unavailableModel
import si.goat.mobile.features.threads.maskProviderEmail
import si.goat.mobile.features.threads.normalizeProviderAccent
import si.goat.mobile.features.threads.providerInstanceDisplayName
import si.goat.mobile.features.threads.detail.ComposerCompactModelTrigger
import si.goat.mobile.features.threads.detail.ModelPickerProviderTab
import si.goat.mobile.features.threads.detail.ModelPickerStage
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PickerEffortStage
import si.goat.mobile.features.threads.detail.PickerModelStage
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog

/** AND-B29-L3: several accounts of one provider stay apart in the catalog, the model picker and the composer. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = Application::class)
class Beta29MultiAccountTest {

    private val context = ApplicationProvider.getApplicationContext<Context>()

    private fun provider(
        instanceId: String,
        driver: String,
        name: String? = null,
        accent: String? = null,
        email: String? = null,
        label: String? = null,
        enabled: Boolean = true,
        models: List<String> = listOf("gpt-6.3-astra"),
    ): JSONObject = JSONObject().put("instanceId", instanceId).put("driver", driver).put("enabled", enabled).apply {
        name?.let { put("displayName", it) }
        accent?.let { put("accentColor", it) }
        put(
            "probe",
            JSONObject().put("installed", true).put("status", "ready")
                .put("auth", JSONObject().put("status", "authenticated").apply { email?.let { put("email", it) }; label?.let { put("label", it) } })
                .put("models", JSONArray().apply { models.forEach { put(JSONObject().put("slug", it).put("name", it.uppercase())) } }),
        )
    }

    private fun frame(vararg providers: JSONObject) =
        JSONObject().put("type", "providers").put("providers", JSONArray(providers.toList()))

    private fun catalog(vararg providers: JSONObject): List<ComposerModelOption> =
        LiveGoatCoreClientUsageAndCatalog { 0L }.apply { handleProvidersFrame("env-1", frame(*providers)) }.availableModels("env-1")

    private fun List<ComposerModelOption>.of(instanceId: String) = first { it.providerInstanceId == instanceId }

    private fun select(option: ComposerModelOption) =
        ComposerSelection(modelId = option.id, modelLabel = option.label, providerInstanceId = option.providerInstanceId)

    private val twoCodex = arrayOf(
        provider("codex", "codex", "Codex", email = "jun@goat.si"),
        provider("work", "codex", "work", accent = "#FF8800", email = "work@goat.si", label = "ChatGPT Pro"),
        provider("claudeAgent", "claudeAgent", "Claude", models = listOf("opus")),
    )

    // ---- Layer 1: the providers frame ----

    @Test
    fun aCodexAccountNamedWorkKeepsItsDriverColourAndLabel() {
        val work = catalog(*twoCodex).of("work")
        assertEquals("codex", work.providerDriver)
        assertEquals("#FF8800", work.providerAccentColor)
        assertEquals("ChatGPT Pro", work.providerAccountLabel)
        assertEquals("w•••@goat.si", work.providerMaskedEmail)
        assertTrue(work.providerHasSiblings)
        assertEquals("work", work.provider)
    }

    @Test
    fun theCatalogShowsTheTypedNameElseTheAutomaticOne() {
        val automatic = provider("codex-2", "codex").put("accountName", "jun@example.com")
        val option = catalog(provider("codex", "codex"), automatic).of("codex-2")
        assertEquals("j•••@example.com", option.provider)
        val typed = catalog(automatic.put("displayName", "Work")).single()
        assertEquals("Work", typed.provider)
    }

    @Test
    fun theUsageLabelStandsInForAMissingSignInLabelAndAddressesStayMasked() {
        val labelled = provider("codex", "codex", "Codex").put("usage", JSONObject().put("accountLabel", "j•••@goat.si"))
        assertEquals("j•••@goat.si", catalog(labelled).single().providerAccountLabel)
        val leaky = catalog(provider("codex", "codex", "Codex", label = "Team jun@goat.si")).single()
        assertEquals("Team j•••@goat.si", leaky.providerAccountLabel)
        assertNull(maskProviderEmail("not an address"))
        assertNull(maskProviderEmail("@goat.si"))
    }

    @Test
    fun extraAccountsWithoutAColourGetDistinctStableOnesAndTheDefaultStaysPlain() {
        val ids = (2..7).map { "codex-$it" }
        val frames = listOf(provider("codex", "codex", "Codex")) + ids.map { provider(it, "codex") }
        val models = catalog(*frames.toTypedArray())
        assertNull(models.of("codex").providerAccentColor)
        assertTrue(models.of("codex").providerHasSiblings)
        val colours = ids.map { checkNotNull(models.of(it).providerAccentColor) }
        assertEquals("every extra account has its own colour", ids.size, colours.toSet().size)
        assertEquals("the order of the frame does not matter", colours, catalog(*frames.reversed().toTypedArray()).let { again -> ids.map { again.of(it).providerAccentColor } })
        assertEquals("Codex 2", models.of("codex-2").provider)
    }

    @Test
    fun aSingleAccountADisabledOneAndRegistryAgentsHaveNoSiblings() {
        val alone = catalog(provider("codex", "codex", "Codex"), provider("codex-2", "codex", enabled = false))
        assertFalse(alone.single().providerHasSiblings)
        val agents = catalog(provider("acpRegistry_kiro", "acpRegistry", "Kiro"), provider("acpRegistry_goose", "acpRegistry", "Goose"))
        assertTrue(agents.none { it.providerHasSiblings || it.providerAccentColor != null })
    }

    @Test
    fun namesAndColoursFollowTheDesktopRules() {
        assertEquals("Codex", providerInstanceDisplayName("codex", "codex", null))
        assertEquals("Codex 2", providerInstanceDisplayName("codex", "codex-2", "Codex"))
        assertEquals("Max", providerInstanceDisplayName("codex", "codex-2", "Codex", "Max"))
        assertEquals("Work", providerInstanceDisplayName("codex", "codex-2", " Work "))
        assertEquals("Claude", providerInstanceDisplayName("claudeAgent", "claudeAgent", null))
        assertEquals("j•••@example.com", providerInstanceDisplayName("codex", "codex-2", null, "jun@example.com"))
        assertEquals("Work", providerInstanceDisplayName("codex", "codex-2", "Work", "jun@example.com"))
        assertEquals("Codex 2", providerInstanceDisplayName("codex", "codex-2", null, null))
        assertEquals("#aB12cd", normalizeProviderAccent(" #aB12cd "))
        listOf(null, "", "red", "#fff", "#12345G").forEach { assertNull(normalizeProviderAccent(it)) }
    }

    @Test
    fun everyAutomaticColourIsVisibleOnLightAndDarkCards() {
        for (hex in PROVIDER_ACCOUNT_COLORS) {
            for (palette in listOf(GoatTokens.LightColors, GoatTokens.DarkColors)) {
                val ratio = contrast(Color(android.graphics.Color.parseColor(hex)), palette.card)
                assertTrue("$hex on dark=${palette.isDark} is $ratio", ratio >= 3.0)
            }
        }
    }

    @Test
    fun aColourPickedOnThisPhoneReachesTheOpenThreadWithoutANewFrame() = runTest {
        val bridge = FakeNativeClientBridge()
        val live = LiveGoatCoreClient(penChannel = PenChannel.RELEASE, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler), alertContext = context)
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac","hello":{"capabilities":[]}}""")
        bridge.emitInboundFrame("env-1", "sock-1", frame(provider("codex", "codex", "Codex"), provider("codex-2", "codex", "Work")).toString())
        runCurrent()
        val frames = live.runtime.frames
        val before = frames.usageAndCatalog.availableModels("env-1").of("codex-2").providerAccentColor
        assertNotNull(before)
        val scoped = HostScopedThreadId.format("env-1", "thr-1")
        val thread = live.observeThread(scoped)
        fun shown() = thread.value!!.availableModels.first { it.providerInstanceId == "codex-2" }.providerAccentColor
        assertEquals(before, shown())
        frames.pickProviderAccent("env-1", "codex-2", "#123456")
        assertEquals("#123456", shown())
        assertEquals("#123456", frames.usageAndCatalog.availableModels("env-1").of("codex-2").providerAccentColor)
        assertEquals("#123456", frames.usageAndCatalog.providerAccountsStore.entries("env-1")!!.first { it.instanceId == "codex-2" }.accentColor)
        frames.pickProviderAccent("env-1", "codex-2", null)
        assertEquals(before, frames.usageAndCatalog.availableModels("env-1").of("codex-2").providerAccentColor)
    }

    // ---- Layer 2: the glyph ----

    @Test
    fun theDriverDecidesTheGlyph() {
        assertEquals(GoatProviderKind.CODEX, GoatProviderKind.resolveInstance("codex", "work", "work"))
        assertEquals(GoatProviderKind.CLAUDE, GoatProviderKind.resolveInstance("claudeAgent", "codex-like", "My Codex", "gpt-6"))
        assertEquals("a registry agent is named by its name", GoatProviderKind.GENERIC, GoatProviderKind.resolveInstance("acpRegistry", "acpRegistry_1", "Gemini CLI"))
        assertEquals("but not by its model", GoatProviderKind.ACP, GoatProviderKind.resolveInstance("acpRegistry", "acpRegistry_kiro", "Kiro", "gpt-6"))
        assertEquals("a driver this app does not know", GoatProviderKind.CLAUDE, GoatProviderKind.resolveInstance("newDriver", "work", "Claude work"))
        assertEquals("without a driver the instance id counts", GoatProviderKind.GROK, GoatProviderKind.resolveInstance(null, "grok-2", "work"))
        assertEquals("then the name", GoatProviderKind.CLAUDE, GoatProviderKind.resolveInstance(null, "work", "Claude work"))
        assertEquals("then the model", GoatProviderKind.CODEX, GoatProviderKind.resolveInstance(null, "work", "work", "gpt-6.3-astra"))
    }

    // ---- Layer 3: picker state ----

    @Test
    fun accountsWithOneNameShareATabAndKeepTheirOwnModels() {
        val models = catalog(provider("codex", "codex", "Team"), provider("codex-2", "codex", "Team", models = listOf("gpt-6.3-astra", "gpt-6-luna")))
        val tabs = ModelPickerState.dockTabs(models).filterIsInstance<ModelPickerProviderTab.Provider>()
        assertEquals(listOf(ModelPickerProviderTab.Provider("codex", "Codex")), tabs)
        val state = ModelPickerState.open(select(models.of("codex-2"))).openModelList()
        assertEquals("codex-2", state.activeAccount(models, "codex")?.providerInstanceId)
        assertEquals(2, state.visibleModels(models).size)
        assertEquals(listOf("codex"), state.selectAccount(models.of("codex")).visibleModels(models).map { it.providerInstanceId })
        assertEquals(2, ModelPickerState.groups(models, "").size)
    }

    @Test
    fun aRenamedAccountStaysChosen() {
        val before = catalog(*twoCodex)
        val state = ModelPickerState.open(select(before.of("codex"))).openModelList().selectAccount(before.of("work"))
        val after = catalog(twoCodex[0], provider("work", "codex", "Office"), twoCodex[2])
        assertEquals(ModelPickerProviderTab.Provider("codex", "Codex"), state.activeTab(after))
        assertEquals("Office", state.activeAccount(after, "codex")?.provider)
        assertEquals("Search Office models", state.searchPlaceholder(after))
    }

    @Test
    fun aModelOnlyTheOtherAccountHasNeverBorrowsThatAccountsIdentity() {
        val models = catalog(provider("codex", "codex", "Codex", models = listOf("gpt-6-luna")), provider("codex-2", "codex", "Work"))
        val selection = ComposerSelection(modelId = "gpt-6.3-astra", modelLabel = "Astra", providerInstanceId = "codex")
        val lent = checkNotNull(ComposerModelOption.resolve(models, selection.modelId, selection.providerInstanceId))
        assertEquals("codex-2", lent.providerInstanceId)
        assertNull(lent.accountIn(selection))
        assertEquals("codex", ModelPickerState.open(selection).openModelList().activeAccount(models, "codex")?.providerInstanceId)
        assertNotNull(lent.accountIn(select(lent)))
        assertEquals("the chosen account's own name", "Codex", models.accountOf(selection)?.provider)
        val gone = models.filterNot { it.providerInstanceId == "codex" }.map { it.copy(isUnavailable = true) }
        assertNull("nor when it lists nothing at all", gone.accountOf(selection))
        assertNull("the sibling is signed out, the chosen account is not", unavailableModel(ThreadUiState(availableModels = gone, composerSelection = selection)))
    }

    @Test
    fun aBotModelChangeIsNeverSavedToAnotherAccount() = runTest {
        val bridge = FakeNativeClientBridge()
        val live = LiveGoatCoreClient(penChannel = PenChannel.RELEASE, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler), alertContext = context)
        val list = frame(provider("codex", "codex", "Codex", models = listOf("gpt-6-luna")), provider("codex-2", "codex", "Work"))
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac","hello":{"capabilities":[]}}""")
        bridge.emitInboundFrame("env-1", "sock-1", list.toString())
        runCurrent()
        val models = live.runtime.frames.usageAndCatalog.availableModels("env-1")
        suspend fun change(account: String) = LiveGoatBotModelSelection.performSelectModel(
            selection = ComposerSelection(modelId = "gpt-6.3-astra", modelLabel = "Astra", effort = "High", providerInstanceId = account),
            route = BotTargetRoute("env-1", targetNodeId = null, isRemoteHub = false, expectedPoolOwner = null, hostStatus = null),
            profile = null, botKey = "bot-1", rawTid = "thr-1", isPrimarySessionThread = false, available = models, runtime = live.runtime,
            generationCounter = AtomicLong(), freshCid = { "c" }, onCacheRemoteProfile = {}, onSetOverride = {}, onClearOverrideIfGeneration = {},
            onSetDeferred = {}, pendingOverride = null, relayedModeRefusal = { "" }, buildResult = { error("not needed") },
        )
        val refused = change("codex")
        assertTrue(refused.toString(), refused is M4CResult.Failure)
        assertTrue("nothing goes out for the sibling", bridge.sentRpcs.none { it.method == "change_thread" })
        runCatching { change("codex-2") }
        assertEquals("codex-2", JSONObject(bridge.sentRpcs.single { it.method == "change_thread" }.paramsJson).getJSONObject("modelSelection").getString("instanceId"))
    }

    @Test
    fun aStaleAccountIsCorrectedOnlyWhenTheModelWasSwitched() = runTest {
        suspend fun sentAccount(running: String, chosen: String): String? {
            val bridge = FakeNativeClientBridge()
            val live = LiveGoatCoreClient(penChannel = PenChannel.RELEASE, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler), alertContext = context)
            bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1","label":"Mac","hello":{"capabilities":[]}}""")
            val list = frame(provider("claudeAgent", "claudeAgent", "Claude", models = listOf("opus")), provider("pi", "pi", "Pi", models = listOf("shared", "default")))
            bridge.emitInboundFrame("env-1", "sock-1", list.toString())
            runCurrent()
            // buildResult needs a bot session; what matters here is the frame that was sent before it.
            runCatching { LiveGoatBotModelSelection.performSelectModel(
                selection = ComposerSelection(modelId = chosen, modelLabel = chosen, effort = "High", providerInstanceId = "claudeAgent"),
                route = BotTargetRoute("env-1", targetNodeId = null, isRemoteHub = false, expectedPoolOwner = null, hostStatus = null),
                profile = checkNotNull(parseLiveBotProfile(JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("sessionThreadId", "thr-main").put("defaultModelSelection", JSONObject().put("instanceId", "claudeAgent").put("model", running)))),
                botKey = "goat", rawTid = "thr-1", isPrimarySessionThread = false, available = live.runtime.frames.usageAndCatalog.availableModels("env-1"),
                runtime = live.runtime, generationCounter = AtomicLong(), freshCid = { "c" }, onCacheRemoteProfile = {}, onSetOverride = {},
                onClearOverrideIfGeneration = {}, onSetDeferred = {}, pendingOverride = null, relayedModeRefusal = { "" }, buildResult = { error("not needed") },
            ) }
            return bridge.sentRpcs.firstOrNull { it.method == "change_thread" }?.let { JSONObject(it.paramsJson).getJSONObject("modelSelection").getString("instanceId") }
        }
        assertEquals("a switch to a model only Pi has", "pi", sentAccount("opus", "shared"))
        assertNull("only the effort changed", sentAccount("shared", "shared"))
        assertNull("every provider has its own default", sentAccount("opus", "default"))
    }

    @Test
    fun aLongAccountNameLeavesRoomForTheMicrophone() {
        val models = catalog(provider("codex", "codex", "Codex"), provider("codex-2", "codex", "A very long account name for the research team", models = listOf("gpt-6.3-astra-with-a-long-name")))
        val long = models.of("codex-2")
        for (expanded in listOf(true, false)) {
            var microphone = 0
            var density = 1f
            val screen = Beta25TestScreen {
                GoatNativeTheme {
                    density = LocalDensity.current.density
                    Box(Modifier.width(320.dp)) {
                        GoatComposerCapsule(
                            leading = { Box(Modifier.size(48.dp)) }, field = {}, action = { Box(Modifier.size(48.dp)) }, expanded = expanded,
                            rail = {
                                val chip = Modifier.weight(1f, fill = false)
                                ComposerCompactModelTrigger(select(long), long, true, {}, chip, expanded)
                                Box(Modifier.size(48.dp).onGloballyPositioned { microphone = it.size.width })
                            },
                        )
                    }
                }
            }
            try { assertEquals("expanded=$expanded", 48, Math.round(microphone / density)) } finally { screen.close() }
        }
    }

    // ---- Layer 3: what the screens show ----

    private fun stageTwo(models: List<ComposerModelOption>, start: ModelPickerState, check: Beta25TestScreen.(() -> ModelPickerState) -> Unit) {
        var state by mutableStateOf(start)
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                PickerModelStage(
                    models = models, picker = state, onSelectTab = { state = state.selectTab(it) }, onSelectAccount = { state = state.selectAccount(it) }, onQueryChange = { state = state.updateQuery(it) },
                    onBack = {}, onChoose = { state = state.chooseModel(it) }, onEffort = {}, onMode = {}, onRuntimeMode = {}, onTogglePersistent = {},
                    onToggleShowLegacy = {}, onToggleManageHidden = {}, onToggleHidden = {}, onToggleFavorite = {},
                )
            }
        }
        try { screen.check { state } } finally { screen.close() }
    }

    @Test
    fun theAccountMenuNamesTheAccountAndSwitchesToItsSibling() {
        val models = catalog(*twoCodex)
        stageTwo(models, ModelPickerState.open(select(models.of("work"))).openModelList()) { state ->
            click("work · w•••@goat.si")
            assertTrue("the menu also says the plan", has("w•••@goat.si · ChatGPT Pro"))
            click("j•••@goat.si")
            assertEquals("codex", state().activeAccount(models, "codex")?.providerInstanceId)
            assertTrue(texts().toString(), has("Codex · j•••@goat.si"))
            assertFalse("a raw address is never drawn", texts().any { "jun@goat.si" in it || "work@goat.si" in it })
        }
        stageTwo(models, ModelPickerState.open(select(models.of("claudeAgent"))).openModelList()) {
            assertFalse("one account needs no menu", texts().any { "•••" in it })
        }
    }

    @Test
    fun favoritesAndSearchSayWhichAccountAModelBelongsTo() {
        val models = catalog(*twoCodex)
        val open = ModelPickerState.open(select(models.of("claudeAgent"))).openModelList().selectTab(ModelPickerProviderTab.Favorites)
        stageTwo(models, open.updateQuery("gpt")) {
            assertTrue(has("GPT-6.3-ASTRA, Codex"))
            assertTrue(has("GPT-6.3-ASTRA, work"))
            assertEquals("the row pill, the tab says Codex", 1, texts().count { it == "work" })
        }
        stageTwo(models, open.updateQuery("opus")) {
            assertEquals("a single account has a tab and no pill", 1, texts().count { it == "Claude" })
        }
    }

    @Test
    fun stageOneAndTheComposerNameTheAccountOnlyWhenThereAreSeveral() {
        val models = catalog(*twoCodex)
        fun shown(option: ComposerModelOption, content: @androidx.compose.runtime.Composable (ComposerSelection) -> Unit): List<String> {
            val screen = Beta25TestScreen { GoatNativeTheme { content(select(option)) } }
            return try { screen.texts() } finally { screen.close() }
        }
        val work = models.of("work")
        val claude = models.of("claudeAgent")
        for ((option, expected) in listOf(work to 1, claude to 0)) {
            val name = option.provider
            assertEquals(expected, shown(option) { PickerEffortStage(option, ModelPickerState.open(it), {}, {}, {}, {}, {}) }.count { it == name })
            for (expanded in listOf(false, true)) {
                val composer = shown(option) { ComposerCompactModelTrigger(it, option, true, {}, expanded = expanded) }
                assertEquals("the composer shows its logo, and TalkBack reads the name: $composer", 0, composer.count { it == name })
            }
        }
        val screen = Beta25TestScreen { GoatNativeTheme { ComposerCompactModelTrigger(select(work), work, true, {}) } }
        try { assertTrue(screen.has("Model GPT-6.3-ASTRA, work. Change model and effort")) } finally { screen.close() }
    }

    private fun contrast(a: Color, b: Color): Double {
        fun channel(v: Float): Double = if (v <= 0.04045f) v / 12.92 else Math.pow((v + 0.055) / 1.055, 2.4)
        fun luminance(c: Color) = 0.2126 * channel(c.red) + 0.7152 * channel(c.green) + 0.0722 * channel(c.blue)
        val (hi, lo) = listOf(luminance(a), luminance(b)).sortedDescending()
        return (hi + 0.05) / (lo + 0.05)
    }
}
