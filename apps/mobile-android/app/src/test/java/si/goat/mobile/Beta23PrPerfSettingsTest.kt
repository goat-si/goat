package si.goat.mobile

import androidx.compose.foundation.layout.Column
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.w3c.dom.Element
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.ProvideGoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.DecisionHistoryQuery
import si.goat.mobile.features.inbox.LiveReviewDecisionsRepository
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.pairing.flow.PairingViewCard
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestBaseComparison
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestMergeMethod
import si.goat.mobile.features.prs.data.PullRequestMergeability
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestUpdateMethod
import si.goat.mobile.features.prs.detail.PullRequestDetailViewModel
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.RustPreferencesStoreAdapter
import si.goat.mobile.features.settings.RustWave2SettingsAdapter
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsAppCaches
import si.goat.mobile.features.settings.SettingsArchivedThread
import si.goat.mobile.features.settings.SettingsEnvironmentCache
import si.goat.mobile.features.settings.SettingsHostSection
import si.goat.mobile.features.settings.SettingsLiveSubscriptionStore
import si.goat.mobile.features.settings.SettingsPartialSnapshot
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.notifications.InMemoryLockScreenPreviewStore
import si.goat.mobile.features.settings.notifications.SettingsNotificationPrivacyController
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsControlRowBridge
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsSubScreenBody
import si.goat.mobile.features.settings.pages.TerminalAppearancePreview
import si.goat.mobile.features.settings.pages.offSwitchColors
import si.goat.mobile.features.settings.pages.settingsSubScreenBody
import si.goat.mobile.features.settings.settingsPartialSource
import si.goat.mobile.features.settings.snapshotFor
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .23 lane A3: pull request actions, the decision_list burst, Settings loading, contrast and translations. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta23PrPerfSettingsTest {

    @Before
    fun setUp() {
        SettingsLiveSubscriptionStore.resetForTesting()
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        RuntimeEnvironment.getApplication().getSharedPreferences("goat2_settings_local_prefs", 0).edit().clear().commit()
    }

    @After
    fun tearDown() {
        SettingsLiveSubscriptionStore.resetForTesting()
        RustPreferencesStoreAdapter.resetForTests()
        RustWave2SettingsAdapter.resetForTests()
        Dispatchers.resetMain()
    }

    // ---- P0: pull request actions ----

    /** The head rule of pr_writes_authorization.rs and actions_v1.rs for the actions this phone offers. */
    private fun hostRefuses(input: PullRequestActionInput) =
        input.headSha != null && input.action != PullRequestAction.MERGE

    private fun offering(base: PullRequestDetail, action: PullRequestAction): PullRequestDetail {
        val all = base.copy(
            capabilities = base.capabilities.copy(
                actions = PullRequestAction.entries, deleteBranch = true, updateMethods = PullRequestUpdateMethod.entries,
            ),
            viewerPermissions = base.viewerPermissions.copy(
                actions = PullRequestAction.entries, updateMethods = PullRequestUpdateMethod.entries,
            ),
            state = PullRequestState.OPEN, isDraft = false, mergeability = PullRequestMergeability.MERGEABLE,
            autoMergeEnabled = false, headSha = HEAD,
        )
        return when (action) {
            PullRequestAction.REOPEN -> all.copy(state = PullRequestState.CLOSED)
            PullRequestAction.REVERT, PullRequestAction.DELETE_BRANCH -> all.copy(state = PullRequestState.MERGED)
            PullRequestAction.READY -> all.copy(isDraft = true)
            PullRequestAction.UPDATE_BRANCH -> all.copy(baseComparison = PullRequestBaseComparison.BEHIND, behindBy = 2)
            PullRequestAction.APPROVE_WORKFLOWS -> all.copy(workflowApprovalsRequired = 1)
            PullRequestAction.DISABLE_AUTO_MERGE -> all.copy(autoMergeEnabled = true)
            else -> all
        }
    }

    private fun TestScope.sentFor(action: PullRequestAction): Pair<PullRequestActionInput, PullRequestDetailViewModel> {
        val preview = PreviewGoatCoreClient()
        val sent = mutableListOf<PullRequestActionInput>()
        val client = object : GoatCoreClient by preview {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> =
                CoreValueResult.Success(offering((preview.loadPullRequestDetail(ref) as CoreValueResult.Success).value, action))

            override suspend fun runPullRequestAction(input: PullRequestActionInput): CoreValueResult<Unit> {
                sent += input
                return if (hostRefuses(input)) CoreValueResult.Failure("Operation not permitted.") else CoreValueResult.Success(Unit)
            }
        }
        val vm = PullRequestDetailViewModel(
            PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537), client, ThreadDraftStore(),
            backgroundScope, UnconfinedTestDispatcher(testScheduler),
        )
        runCurrent()
        when (action) {
            PullRequestAction.MERGE, PullRequestAction.ENABLE_AUTO_MERGE, PullRequestAction.DISABLE_AUTO_MERGE -> {
                vm.requestConfirmMerge(action, PullRequestMergeMethod.SQUASH)
                vm.confirmPendingAction()
            }
            else -> vm.performAction(action)
        }
        runCurrent()
        assertEquals("$action must be sent once", 1, sent.size)
        return sent.single() to vm
    }

    @Test
    fun closeIsSentWithoutTheHeadAndAccepted() = runTest {
        val (input, vm) = sentFor(PullRequestAction.CLOSE)
        assertNull("The computer refuses Close with a head", input.headSha)
        assertNull(vm.state.value.alert)
    }

    @Test
    fun disableAutoMergeIsSentWithoutTheHeadAndAccepted() = runTest {
        val (input, vm) = sentFor(PullRequestAction.DISABLE_AUTO_MERGE)
        assertNull("The computer refuses Disable auto merge with a head", input.headSha)
        assertNull(input.mergeMethod)
        assertNull(vm.state.value.alert)
    }

    @Test
    fun everyActionFollowsTheComputersHeadRule() = runTest {
        for (action in PullRequestAction.entries) {
            val (input, vm) = sentFor(action)
            // GitHub and GitLab refuse auto merge with a head (Beta .25 D4-NEW-02), so only a merge carries one.
            assertEquals("$action", if (action == PullRequestAction.MERGE) HEAD else null, input.headSha)
            assertNull("$action was refused", vm.state.value.alert)
        }
    }

    // ---- PERF-04: decision_list ----

    @Test
    fun decisionListIsNeverSentToAComputer() = runTest {
        val bridge = FakeNativeClientBridge()
        val client = attach(bridge, UnconfinedTestDispatcher(testScheduler))
        // What every computer answers: the frame does not exist for phones.
        bridge.rpcResponder = { rpc -> (rpc.method != "decision_list") to "{}" }
        bridge.emitInboundFrame(
            ENV, bridge.openedManagedSockets.last().second.socketId,
            """{"type":"inbox","items":[{"id":"dec-1","source":"decision","title":"Ship it?","status":"open"}]}""",
        )
        runCurrent()
        repeat(3) {
            assertTrue(client.settingsSuite.loadSnapshot() is M4CResult.Success)
            assertTrue(client.settingsSuite.refreshDecisions(includeClosed = it % 2 == 0) is M4CResult.Success)
        }
        // A new repository per visit, as DecisionsRouteScreen makes one.
        repeat(3) {
            val page = LiveReviewDecisionsRepository(client).loadDecisions(DecisionHistoryQuery.of(ENV, includeClosed = true)).getOrThrow()
            assertEquals(listOf("Ship it?"), page.items.map { item -> item.title })
        }
        val snapshot = (client.settingsSuite.refreshDecisions(includeClosed = false) as M4CResult.Success).value
        assertEquals("Open decisions still come from the inbox feed", listOf("dec-1"), snapshot.decisions.map { it.id })
        assertEquals(0, bridge.sentRpcs.count { it.method == "decision_list" })
    }

    // ---- PERF-05: Settings opens without waiting for a computer ----

    private fun TestScope.openSettings(
        bridge: FakeNativeClientBridge,
        answer: ((FakeNativeClientBridge.SentRpc) -> Pair<Boolean, String>?)? = null,
    ): SettingsSuiteViewModel {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        val client = attach(bridge, dispatcher)
        val vm = SettingsSuiteViewModelHolder().forClient(client, RuntimeEnvironment.getApplication())
        vm.load()
        runCurrent()
        if (answer != null) for (rpc in bridge.sentRpcs.toList()) {
            val (ok, json) = answer(rpc) ?: continue
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = rpc.environmentId, requestId = rpc.requestId,
                    method = rpc.method, ok = ok, resultJson = json,
                ),
            )
        }
        runCurrent()
        return vm
    }

    private fun SettingsSuiteViewModel.toggle(route: SettingsRoute, id: String): Boolean? =
        uiState.value.page(route)?.sections?.flatMap { it.controls }?.filterIsInstance<SettingsControl.Toggle>()?.firstOrNull { it.id == id }?.checked

    @Test
    fun appearanceIsDrawnAndSavedWhileTheComputerStaysSilent() = runTest {
        val bridge = FakeNativeClientBridge() // No answer to anything.
        val vm = openSettings(bridge)
        assertNotNull("Appearance waits for the computer", vm.uiState.value.page(SettingsRoute.APPEARANCE))
        assertEquals(false, vm.toggle(SettingsRoute.APPEARANCE, SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM))
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM, true))
        vm.apply(SettingsMutation.Step(SettingsControlIds.APPEARANCE_TEXT_SIZE, 18))
        runCurrent()
        assertEquals("The switch waits for the computer", true, vm.toggle(SettingsRoute.APPEARANCE, SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM))
        assertFalse(vm.uiState.value.isMutating)
        assertTrue("The computer's pages are still loading", vm.uiState.value.loadState is SettingsSuiteLoadState.Loading)
        advanceUntilIdle()
        assertTrue(vm.uiState.value.loadState is SettingsSuiteLoadState.Loaded)
        assertEquals("The load overwrote the choice", true, vm.toggle(SettingsRoute.APPEARANCE, SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM))
    }

    @Test
    fun theComputersSectionsAreAskedForTogether() = runTest {
        val bridge = FakeNativeClientBridge()
        val vm = openSettings(bridge)
        advanceTimeBy(1_000)
        runCurrent()
        val asked = bridge.sentRpcs.map { it.method }.toSet()
        assertTrue("One silent answer holds back the rest: $asked", asked.containsAll(setOf("list_scheduled_tasks", "memory_list_files", "bot_channel")))
        advanceTimeBy(16_000)
        runCurrent()
        assertTrue("Settings took longer than one answer's time limit", vm.uiState.value.loadState is SettingsSuiteLoadState.Loaded)
    }

    @Test
    fun oneSilentSectionHoldsBackOnlyItsOwnPage() = runTest {
        val bridge = FakeNativeClientBridge()
        val vm = openSettings(bridge) { rpc -> if (rpc.method == "memory_list_files") true to MEMORY_FILES else null }
        advanceTimeBy(1_000)
        runCurrent()
        val state = vm.uiState.value
        assertTrue(state.loadState is SettingsSuiteLoadState.Loading)
        assertEquals(SettingsSubScreenBody.Ready, settingsSubScreenBody(state, SettingsRoute.MEMORY))
        assertEquals(listOf("notes.md"), state.snapshotFor(SettingsRoute.MEMORY)?.memory?.map { it.path })
        assertEquals("Channels has no answer yet", SettingsSubScreenBody.Loading, settingsSubScreenBody(state, SettingsRoute.CHANNELS))
        assertEquals("Deleting the account needs everything", SettingsSubScreenBody.Loading, settingsSubScreenBody(state, SettingsRoute.ACCOUNT_DELETE))
    }

    @Test
    fun openingMemoryDuringTheFirstLoadLeavesTheOtherPagesLoading() = runTest {
        val bridge = FakeNativeClientBridge()
        val vm = openSettings(bridge) { rpc -> if (rpc.method == "memory_list_files") true to MEMORY_FILES else null }
        advanceTimeBy(1_000)
        runCurrent()
        // The Memory page asks for its files itself and stores a snapshot while the first load still runs.
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "memory_list_files") MEMORY_FILES else "{}" }
        vm.loadMemoryFiles(ENV)
        runCurrent()
        bridge.rpcResponder = null
        assertTrue("Memory did not finish first", vm.uiState.value.loadState is SettingsSuiteLoadState.Loaded)
        assertEquals(SettingsSubScreenBody.Ready, settingsSubScreenBody(vm.uiState.value, SettingsRoute.MEMORY))
        val waiting = listOf(SettingsRoute.CHANNELS, SettingsRoute.ACCOUNT_DELETE)
        for (route in waiting) assertEquals("$route", SettingsSubScreenBody.Loading, settingsSubScreenBody(vm.uiState.value, route))
        advanceUntilIdle()
        for (route in waiting) assertEquals("$route", SettingsSubScreenBody.Ready, settingsSubScreenBody(vm.uiState.value, route))
        assertEquals(listOf("notes.md"), vm.uiState.value.snapshotFor(SettingsRoute.MEMORY)?.memory?.map { it.path })
    }

    @Test
    fun accountSaysItIsStillCheckingWebSessions() = runTest {
        val snapshot = (PreviewGoatCoreClient().settingsSuite.loadSnapshot() as M4CResult.Success).value
        fun checking(settled: Set<SettingsHostSection>) =
            SettingsSuiteUiState(loadState = SettingsSuiteLoadState.Loading, partial = SettingsPartialSnapshot(snapshot, settled))
                .snapshotFor(SettingsRoute.ACCOUNT)?.webSessionsLoading
        assertEquals(true, checking(emptySet()))
        assertEquals(false, checking(setOf(SettingsHostSection.ACCOUNT)))
    }

    @Test
    fun alertsFromAgentsAreSavedDuringTheFirstLoad() = runTest {
        val preview = PreviewGoatCoreClient().settingsSuite
        val shown = (preview.loadSnapshot() as M4CResult.Success).value.let {
            it.copy(notifications = it.notifications.copy(agentScope = SettingsAgentAlertScope.ALL_AGENTS, canWriteNotifications = true))
        }
        val saved = mutableListOf<SettingsAgentAlertScope>()
        val service = object : SettingsSuiteService by preview {
            override suspend fun setAgentAlertScope(scope: SettingsAgentAlertScope): M4CResult<SettingsSuiteSnapshot> {
                saved += scope
                return M4CResult.Success(shown.copy(notifications = shown.notifications.copy(agentScope = scope)))
            }
        }
        val state = MutableStateFlow(SettingsSuiteUiState(loadState = SettingsSuiteLoadState.Loading, partial = SettingsPartialSnapshot(shown)))
        SettingsNotificationPrivacyController(state, service, InMemoryLockScreenPreviewStore(), backgroundScope, Mutex()) {}
            .handle(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE, SettingsAgentAlertScope.OWNED_AGENTS_ONLY.ordinal))
        runCurrent()
        assertEquals("The tap did nothing", listOf(SettingsAgentAlertScope.OWNED_AGENTS_ONLY), saved)
    }

    @Test
    fun aPhoneSettingKeepsWhatTheComputerSent() = runTest {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "list_scheduled_tasks") TASKS else if (rpc.method == "memory_list_files") MEMORY_FILES else "{}" }
        val vm = openSettings(bridge)
        advanceUntilIdle()
        fun loaded() = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertEquals(listOf("Daily brief"), loaded().scheduledTasks.map { it.title })
        bridge.rpcResponder = null
        bridge.sentRpcs.clear()
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_WORD_BREAK, true))
        runCurrent()
        assertTrue(loaded().appearance.codeWordBreak)
        assertEquals(listOf("Daily brief"), loaded().scheduledTasks.map { it.title })
        assertEquals("A phone setting asks no computer", emptyList<String>(), bridge.sentRpcs.map { it.method })
    }

    @Test
    fun appearanceAlsoOpensBehindTheAppsOwnClientWrapper() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        val live = attach(FakeNativeClientBridge(), dispatcher)
        // MainActivity gives Settings this wrapper, never the live client itself.
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV, cutoverState = MutableStateFlow(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live }, scope = backgroundScope, ioDispatcher = dispatcher,
        )
        runCurrent()
        val vm = SettingsSuiteViewModelHolder().forClient(gated, RuntimeEnvironment.getApplication())
        vm.load()
        runCurrent()
        assertTrue(vm.uiState.value.loadState is SettingsSuiteLoadState.Loading)
        assertEquals(SettingsSubScreenBody.Ready, settingsSubScreenBody(vm.uiState.value, SettingsRoute.APPEARANCE))
        assertNull("A demo client has no computer behind it", settingsPartialSource(PreviewGoatCoreClient().settingsSuite))
    }

    // ---- Live QA: contrast ----

    @Test
    fun anOffSwitchStandsOutInEveryTheme() {
        for ((name, tokens) in everyTheme()) {
            val off = offSwitchColors(tokens)
            for ((where, around) in listOf("card" to tokens.card, "grouped card" to tokens.groupedCard, "track" to off.track)) {
                assertTrue("$name outline on $where: ${contrast(off.ink, around)}", contrast(off.ink, around) >= 3f)
            }
        }
        val raw = settingsSources().filter { Regex("""(?<![\w.])Switch\(""").containsMatchIn(it.readText()) }.map { it.name }
        assertEquals("Settings pages draw SettingsSwitch", listOf("SettingsSwitch.kt"), raw)
    }

    @Test
    fun terminalPreviewTextIsReadableInEveryTheme() {
        for ((name, tokens) in everyTheme()) {
            onScreen({ ProvideGoatTheme(tokens) { TerminalAppearancePreview(10.5) } }) { screen ->
                assertEquals(5, screen.texts().size)
                for (line in screen.texts()) {
                    val ratio = contrast(screen.textLayout(line).layoutInput.style.color, tokens.terminalCanvas)
                    assertTrue("$name \"$line\" has contrast $ratio", ratio >= 4.5f)
                }
            }
        }
    }

    /** The app's default look and every palette, each in Light and Dark. */
    private fun everyTheme(): Map<String, GoatColorTokens> =
        mapOf("default light" to GoatTokens.LightColors, "default dark" to GoatTokens.DarkColors) +
            GoatThemePaletteId.entries.flatMap { id -> listOf(false, true).map { dark -> "$id dark=$dark" to GoatThemePalettes.tokensFor(id, dark) } }

    // ---- UX-07: translations ----

    @Test
    @Config(qualifiers = "de")
    fun pairingCardSpeaksThePhonesLanguage() {
        val english = listOf("Pairing failed", "Scan again", "Pairing refused", "Not paired", "Pairing not confirmed", "Pairing was not confirmed in time.",
            "Discard and scan again", "Resume pairing", "Connecting to machine…", "Cancel", "Verification code", "Pairing attempt was cancelled.")
        val views = listOf(
            null, PenPairingView.Refused("declined"), PenPairingView.NotPaired("stream_closed"), PenPairingView.Dialling(replacing = false), PenPairingView.NotConfirmed,
            PenPairingView.Discarded, PenPairingView.ConnectOnce, PenPairingView.ReplacementPending,
        )
        for (view in views) onScreen({ GoatNativeTheme(darkTheme = false) { Card(view) } }) { screen ->
            val texts = screen.texts()
            assertTrue("$view drew nothing", texts.isNotEmpty())
            assertEquals("$view", emptyList<String>(), texts.filter { it in english })
        }
    }

    @Composable
    private fun Card(view: PenPairingView?) = PairingViewCard(
        view = view, error = if (view == null) "x" else null, onChangeCodeInput = {}, onScanAgain = {}, onCancelPairing = {},
        onDiscardPending = {}, onResume = {}, onOpenSettings = {}, onEnableNotifications = {}, onDone = {},
    )

    @Test
    fun beta23StringsExistInAllNineLanguages() {
        val res = listOf(File("src/main/res"), File("app/src/main/res"), File("apps/mobile-android/app/src/main/res")).first { it.isDirectory }
        fun read(folder: String): Map<String, String> {
            val file = File(res, "$folder/strings_b23_settings.xml")
            assertTrue("$folder has no strings_b23_settings.xml", file.isFile)
            val nodes = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file).getElementsByTagName("string")
            return (0 until nodes.length).map { nodes.item(it) as Element }.associate { it.getAttribute("name") to it.textContent }
        }
        val english = read("values")
        val slots = Regex("%\\d+\\\$s")
        fun slotsOf(text: String) = slots.findAll(text).map { it.value }.toSortedSet().toList()
        for (locale in listOf("de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh")) {
            val translated = read("values-$locale")
            assertEquals("$locale keys", english.keys, translated.keys)
            for ((key, text) in english) {
                assertTrue("$locale $key is empty", translated.getValue(key).isNotBlank())
                assertEquals("$locale $key", slotsOf(text), slotsOf(translated.getValue(key)))
            }
            val same = english.count { (key, text) -> translated[key] == text && text.count(Char::isLetter) > 12 }
            assertTrue("$locale repeats the English text $same times", same * 50 <= english.size)
        }
    }

    @Test
    @Config(qualifiers = "de")
    fun settingsTextsAreFoundWithTheirNamesFilledIn() {
        val texts = listOf("Pairing refused", "Search matches", "Saved notes.md", "Removed people/ana.md")
        onScreen({ GoatNativeTheme(darkTheme = false) { Column { texts.forEach { Text(localizedSettingsText(it)) } } } }) { screen ->
            val shown = screen.texts()
            assertEquals("Text no catalog knows stays as it is", "Pairing refused", shown[0])
            assertFalse(shown[1] == texts[1])
            assertEquals("notes.md gespeichert", shown[2])
            assertTrue(shown[3], "people/ana.md" in shown[3] && !shown[3].startsWith("Removed"))
        }
    }

    @Test
    @Config(qualifiers = "de")
    fun aNameIsNeverTranslated() {
        val vm = SettingsSuiteViewModel(PreviewGoatCoreClient().settingsSuite)
        val rows = listOf(
            SettingsControl.Action(id = "thread", label = "Remove README", labelIsName = true),
            SettingsControl.Action(id = "button", label = "Remove README"),
            SettingsControl.Info(id = "decision.1", label = "Settings", value = "Open", subtitle = "Remove the old key\nOpen · Worker", labelIsName = true, quoted = "Remove the old key"),
        )
        onScreen({ GoatNativeTheme(darkTheme = false) { Column { rows.forEach { SettingsControlRowBridge(it, null, vm, SettingsActions({ true }, {}, {})) } } } }) { screen ->
            val shown = screen.texts()
            assertEquals("Only the thread keeps its name: $shown", 1, shown.count { it == "Remove README" })
            assertTrue("$shown", "Settings" in shown && "Offen" in shown)
            assertTrue("$shown", shown.any { it.startsWith("Remove the old key\nOffen · ") })
        }
        val snapshot = runBlocking { (PreviewGoatCoreClient().settingsSuite.loadSnapshot() as M4CResult.Success).value }
            .copy(
                archived = listOf(SettingsArchivedThread("t1", "Remove README", "Mac Studio", 1L)),
                caches = listOf("mac" to "Remove Mac", SettingsAppCaches.SHARED_ID to SettingsAppCaches.SHARED_LABEL).map { (id, label) -> SettingsEnvironmentCache(id, label, 5L) },
            )
        val archived = SettingsSuiteUiState(loadState = SettingsSuiteLoadState.Loaded(snapshot)).page(SettingsRoute.ARCHIVED_THREADS)
            ?.sections.orEmpty().flatMap { it.controls }.filterIsInstance<SettingsControl.Action>()
        assertTrue(archived.isNotEmpty() && archived.all { it.labelIsName })
        val storage = SettingsSuiteUiState(loadState = SettingsSuiteLoadState.Loaded(snapshot)).page(SettingsRoute.CLIENT_STORAGE)
            ?.sections.orEmpty().flatMap { it.controls }.filterIsInstance<SettingsControl.Action>().associate { it.label to it.labelIsName }
        assertEquals(true to false, storage["Remove Mac"] to storage[SettingsAppCaches.SHARED_LABEL])
    }

    @Test
    fun noSettingsPageDrawsAnEnglishLiteral() {
        val drawn = Regex("""(?<![A-Za-z])(?:Text\(\s*|text = |contentDescription = |label = \{ Text\(|placeholder = \{ Text\()"[A-Z][a-z]+[^"]*"""")
        val left = settingsSources().flatMap { file ->
            file.readLines().filterNot { it.trim().startsWith("*") || it.trim().startsWith("//") }
                .flatMap { line -> drawn.findAll(line).map { "${file.name}: ${it.value}" } }
        }
        assertEquals(emptyList<String>(), left)
    }

    // ---- Helpers ----

    private fun settingsSources(): List<File> {
        val folder = "src/main/java/si/goat/mobile/features/settings"
        return listOf(File(folder), File("app/$folder"), File("apps/mobile-android/app/$folder")).first { it.isDirectory }
            .walk().filter { it.extension == "kt" }.toList()
    }

    private fun onScreen(content: @Composable () -> Unit, check: (Beta22TestScreen) -> Unit) {
        val screen = Beta22TestScreen(content)
        try {
            screen.settle()
            check(screen)
        } finally {
            screen.close()
        }
    }

    private fun contrast(a: Color, b: Color): Float {
        val (x, y) = a.luminance() to b.luminance()
        return (maxOf(x, y) + 0.05f) / (minOf(x, y) + 0.05f)
    }

    private fun TestScope.attach(bridge: FakeNativeClientBridge, dispatcher: CoroutineDispatcher): LiveGoatCoreClient {
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject().put("environmentId", ENV).put("label", "Mac Studio").put("nodeId", "node-$ENV")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 }))
                    .put("deviceId", "phone-1").put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString(),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = dispatcher, applicationContext = RuntimeEnvironment.getApplication(),
        )
        runCurrent()
        SettingsSuiteViewModelHolder().forClient(client, RuntimeEnvironment.getApplication())
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = bridge.openedManagedSockets.last().second.socketId, attachmentEpoch = 1L, connected = true,
            ),
        )
        runCurrent()
        return client
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean = true.also { data[key] = value }
        override fun remove(key: String) = data.remove(key) != null
    }

    private companion object {
        const val ENV = "env-hub-1"
        const val HEAD = "a66bf5f200006537"
        const val MEMORY_FILES = """{"memoryFiles":[{"path":"notes.md","title":"Notes","kind":"machine"}]}"""
        const val TASKS = """{"scheduledTasks":[{"id":"t1","title":"Daily brief","prompt":"Brief me","enabled":true,"schedule":{"kind":"interval","everyMinutes":60}}]}"""
    }
}
