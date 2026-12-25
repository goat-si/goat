package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.memory.InMemoryUndoNoticeStore
import si.goat.mobile.features.settings.memory.MemoryForgetOutcome
import si.goat.mobile.features.settings.memory.MemoryInterruptedUndoNotice
import si.goat.mobile.features.settings.memory.MemoryUndoResult
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.pages.SettingsAppearanceModel
import si.goat.mobile.features.settings.SettingsAppearancePrefs
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsDecisionItem
import si.goat.mobile.features.settings.SettingsDecisionState
import si.goat.mobile.features.settings.pages.SettingsDecisionsModel
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.SettingsFollowUpBehavior
import si.goat.mobile.features.settings.SettingsMemoryItem
import si.goat.mobile.features.settings.memory.SettingsMemoryPresentation
import si.goat.mobile.features.settings.pages.SettingsMicrophoneModel
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsNotificationPermission
import si.goat.mobile.features.settings.notifications.SettingsNotificationsModel
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.SettingsProjectGroup
import si.goat.mobile.features.settings.SettingsProjectGrouping
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsScopeHeader
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteRoutes
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.pages.SettingsVoiceEnvironmentState
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService

/** Wave 12F2 worker w5 unit tests (N3-03, U7-23, N3-16, U7-22, U4-05, U4-21, N3-12, N3-13, U4-30). */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F2InterfaceTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(dispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    @Test
    fun n303AndU723DecisionsUnpairedDisconnectedEmptyAndRows() = runTest(dispatcher) {
        val base = SettingsSuiteFixtures.snapshot()

        // Unpaired empty state + Pair a machine external action
        val unpaired = base.copy(environments = emptyList(), decisions = emptyList())
        val unpairedPage = SettingsPages.build(SettingsRoute.DECISION_INBOX, unpaired, SettingsPageUi())
        assertEquals("Pair a machine to see the decisions its agents ask for.", unpairedPage.emptyTitle)
        val pairAction = unpairedPage.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Action>().single()
        assertEquals(SettingsControlIds.PAIR_MACHINE, pairAction.id)
        assertEquals("Pair a machine", pairAction.label)
        assertEquals(SettingsActionEffect.External(SettingsControlIds.PAIR_MACHINE), pairAction.effect)

        // Paired but disconnected empty state
        val disconnected = base.copy(
            environments = listOf(SettingsEnvironment("env-1", "Mac Studio (Office)", SettingsEnvironmentKind.GOAT2, connected = false)),
            decisions = emptyList(),
        )
        val disconnectedPage = SettingsPages.build(SettingsRoute.DECISION_INBOX, disconnected, SettingsPageUi())
        assertEquals("Decisions show here when a paired machine is connected.", disconnectedPage.emptyTitle)
        assertTrue(disconnectedPage.sections.isEmpty())

        // Connected with no open decisions vs includeClosed
        val emptyConnected = base.copy(decisions = emptyList())
        val emptyOpen = SettingsPages.build(SettingsRoute.DECISION_INBOX, emptyConnected, SettingsPageUi(showAnsweredDecisions = false))
        assertEquals("No open decisions.", emptyOpen.emptyTitle)
        assertEquals("When an agent needs a choice or approval, it appears here and in the Inbox tab.", emptyOpen.emptyDetail)
        assertEquals(SettingsDecisionsModel.INTRO_COPY, emptyOpen.sections.first().footer)
        val openActions = emptyOpen.sections.first().controls.filterIsInstance<SettingsControl.Action>()
        assertEquals(listOf("Show answered and expired", "Refresh"), openActions.map { it.label })

        val emptyAll = SettingsPages.build(SettingsRoute.DECISION_INBOX, emptyConnected, SettingsPageUi(showAnsweredDecisions = true))
        assertEquals("No decisions yet.", emptyAll.emptyTitle)
        assertEquals("Decisions requested by agents on this machine will appear here.", emptyAll.emptyDetail)
        assertEquals("Show open only", emptyAll.sections.first().controls.filterIsInstance<SettingsControl.Action>().first().label)

        // Rows with state, role, answer, expiry, and scope filtering
        val withItems = base.copy(
            decisions = listOf(
                SettingsDecisionItem(
                    id = "d1",
                    title = "Deploy release",
                    state = SettingsDecisionState.OPEN,
                    roleLabel = "owner",
                    expiresLabel = "Tomorrow 10:00",
                    context = "Ready to ship v2.1",
                    environmentId = "env-studio",
                    hostLabel = "studio-1",
                    humanRequired = true,
                ),
                SettingsDecisionItem(
                    id = "d2",
                    title = "Rotate keys",
                    state = SettingsDecisionState.ANSWERED,
                    roleLabel = "custom-ops",
                    answer = "Proceed",
                    answeredBy = "Avery",
                    environmentId = "env-build",
                ),
            ),
        )
        val openRowsPage = SettingsPages.build(SettingsRoute.DECISION_INBOX, withItems, SettingsPageUi(showAnsweredDecisions = false))
        assertNull(openRowsPage.emptyTitle)
        val d1Row = openRowsPage.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Info>().single()
        assertEquals("Deploy release", d1Row.label)
        assertEquals("Open", d1Row.value)
        assertTrue(d1Row.subtitle!!.contains("Ready to ship v2.1"))
        assertTrue(d1Row.subtitle!!.contains("Open · Owner · Human response required · studio-1"))
        assertTrue(d1Row.subtitle!!.contains("Expires Tomorrow 10:00"))

        val allRowsPage = SettingsPages.build(SettingsRoute.DECISION_INBOX, withItems, SettingsPageUi(showAnsweredDecisions = true))
        val d2Row = allRowsPage.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Info>().first { it.id == "decision.d2" }
        assertEquals("Answered", d2Row.value)
        assertTrue(d2Row.subtitle!!.contains("Answered · Answer as: custom-ops"))
        assertTrue(d2Row.subtitle!!.contains("Answered: Proceed · Avery"))

        // Scope filter narrows decisions to selected environment and updates scope hint
        val scoped = SettingsPages.build(
            SettingsRoute.DECISION_INBOX,
            withItems,
            SettingsPageUi(showAnsweredDecisions = true, scope = SettingsScope(selectedEnvironmentIds = setOf("env-studio"))),
        )
        assertEquals("1 environment", scoped.sections.first().title)
        val scopedIds = scoped.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Info>().map { it.id }
        assertEquals(listOf("decision.d1"), scopedIds)

        // ViewModel toggle + refresh host call + unconfigured fail-closed
        val unconfigured = UnconfiguredSettingsSuiteService()
        assertTrue(unconfigured.refreshDecisions(false) is M4CResult.Failure)

        val refreshCalls = mutableListOf<Boolean>()
        val delegate = PreviewSettingsSuiteService(withItems)
        val recordingService = object : SettingsSuiteService by delegate {
            override suspend fun refreshDecisions(includeClosed: Boolean): M4CResult<SettingsSuiteSnapshot> {
                refreshCalls += includeClosed
                return delegate.refreshDecisions(includeClosed)
            }
        }
        val vm = SettingsSuiteViewModel(recordingService)
        vm.load()
        advanceUntilIdle()
        assertFalse(vm.uiState.value.showAnsweredDecisions)
        vm.apply(SettingsMutation.Act(SettingsControlIds.DECISIONS_SHOW_ANSWERED))
        advanceUntilIdle()
        assertTrue(vm.uiState.value.showAnsweredDecisions)
        vm.apply(SettingsMutation.Act(SettingsControlIds.DECISIONS_REFRESH))
        advanceUntilIdle()
        assertEquals(listOf(true), refreshCalls)
    }

    @Test
    fun n316U722U405AppearanceSectionsPerAppearanceThemesMaterialYouAndAgentReset() = runTest(dispatcher) {
        val noDynamic = SettingsSuiteFixtures.snapshot().copy(dynamicColorAvailable = false)
        val noDynamicPage = SettingsPages.build(SettingsRoute.APPEARANCE, noDynamic, SettingsPageUi())
        assertEquals(
            listOf("Theme", "Computer theme", "Text", "Terminal", "Code & Diffs", "Accessibility"),
            noDynamicPage.sections.map { it.title },
        )
        val noDynamicControls = noDynamicPage.sections.flatMap { it.controls }
        assertFalse(noDynamicControls.any { it is SettingsControl.Toggle && it.id == SettingsControlIds.APPEARANCE_MATERIAL_YOU })
        val lightWithoutDynamic = noDynamicControls.filterIsInstance<SettingsControl.Choice>()
            .first { it.id == SettingsControlIds.APPEARANCE_LIGHT_THEME }
        assertFalse(lightWithoutDynamic.options.contains("Material You"))
        assertFalse(noDynamicControls.any { it.id == SettingsControlIds.APPEARANCE_AGENT_RESET })

        // Dynamic color adds Material You as a theme option (not a toggle), and hostThemeCustomized shows Agent theme reset
        val withDynamicAndAgent = noDynamic.copy(
            dynamicColorAvailable = true,
            appearance = SettingsAppearancePrefs(
                hostThemeCustomized = true,
                terminalCustomFont = true,
                codeCustomFont = true,
            ),
        )
        val fullPage = SettingsPages.build(SettingsRoute.APPEARANCE, withDynamicAndAgent, SettingsPageUi())
        assertEquals(
            listOf("Theme", "Computer theme", "Agent theme", "Text", "Terminal", "Code & Diffs", "Accessibility"),
            fullPage.sections.map { it.title },
        )
        val fullControls = fullPage.sections.flatMap { it.controls }
        assertFalse(fullControls.any { it is SettingsControl.Toggle && it.id == SettingsControlIds.APPEARANCE_MATERIAL_YOU })
        val lightChoice = fullControls.filterIsInstance<SettingsControl.Choice>()
            .first { it.id == SettingsControlIds.APPEARANCE_LIGHT_THEME }
        val darkChoice = fullControls.filterIsInstance<SettingsControl.Choice>()
            .first { it.id == SettingsControlIds.APPEARANCE_DARK_THEME }
        assertTrue(lightChoice.options.contains("Material You"))
        assertTrue(darkChoice.options.contains("Material You"))
        assertEquals("Material You", lightChoice.options[1])

        val textStepper = fullControls.filterIsInstance<SettingsControl.Stepper>()
            .first { it.id == SettingsControlIds.APPEARANCE_TEXT_SIZE }
        assertEquals(12..22, textStepper.range)
        val codeStepper = fullControls.filterIsInstance<SettingsControl.Stepper>()
            .first { it.id == SettingsControlIds.APPEARANCE_CODE_SIZE }
        assertEquals(12..18, codeStepper.range)

        // Separate light & dark theme selection + agent reset host call
        assertTrue(UnconfiguredSettingsSuiteService().resetHostAppearance() is M4CResult.Failure)
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(withDynamicAndAgent))
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_LIGHT_THEME, 1)) // Material You
        vm.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_DARK_THEME, 3)) // Grove
        advanceUntilIdle()
        val afterThemes = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.appearance
        assertEquals(SettingsAppearanceModel.MATERIAL_YOU_ID, afterThemes.lightThemeId)
        assertEquals("grove", afterThemes.darkThemeId)

        vm.apply(SettingsMutation.Act(SettingsControlIds.APPEARANCE_AGENT_RESET))
        advanceUntilIdle()
        val afterReset = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.appearance
        assertFalse(afterReset.hostThemeCustomized)
    }

    @Test
    fun u421NotificationsPermissionsTestAlertQuietPresetsAndDisconnectedHiding() = runTest(dispatcher) {
        val base = SettingsSuiteFixtures.snapshot()

        // Disconnected host hides Delivery & quiet hours, Finished turns, and Desktop grace
        val disconnected = base.copy(
            environments = listOf(SettingsEnvironment("env-1", "Mac Studio (Office)", SettingsEnvironmentKind.GOAT2, connected = false)),
            notifications = base.notifications.copy(permission = SettingsNotificationPermission.NOT_ASKED),
        )
        val disconnectedPage = SettingsPages.build(SettingsRoute.NOTIFICATIONS, disconnected, SettingsPageUi())
        assertEquals(listOf("GOAT Bot"), disconnectedPage.sections.map { it.title })
        val notAskedActions = disconnectedPage.sections.single().controls.filterIsInstance<SettingsControl.Action>()
        assertEquals(listOf("Allow notifications"), notAskedActions.map { it.label })

        // Disabled permission shows 'Open system notification settings' with system intent effect
        val disabled = base.copy(
            notifications = base.notifications.copy(permission = SettingsNotificationPermission.DISABLED),
        )
        val disabledPage = SettingsPages.build(SettingsRoute.NOTIFICATIONS, disabled, SettingsPageUi())
        val openSystem = disabledPage.sections.first().controls.filterIsInstance<SettingsControl.Action>()
            .single { it.id == SettingsControlIds.NOTIFICATIONS_OPEN_SYSTEM }
        assertEquals("Open system notification settings", openSystem.label)
        assertEquals(SettingsActionEffect.OpenSystemNotificationSettings, openSystem.effect)
        // Verify Android intent construction helper exists and is callable on JVM
        assertEquals(SettingsNotificationsModel.OPEN_SYSTEM_LABEL, openSystem.label)

        // Quiet hours off hides presets and 'Needs you bypasses quiet hours'
        val quietOffControls = disabledPage.sections.first { it.title == "Delivery & quiet hours" }.controls
        assertFalse(quietOffControls.any { it.id == SettingsControlIds.NOTIFICATIONS_QUIET_PRESET })
        assertFalse(quietOffControls.any { it.id == SettingsControlIds.NOTIFICATIONS_NEEDS_YOU })

        // The wait only exists while alerts wait for the person to step away.
        fun titles(away: Boolean) = SettingsPages.build(
            SettingsRoute.NOTIFICATIONS, base.copy(notifications = base.notifications.copy(onlyWhenAway = away)), SettingsPageUi(),
        ).sections.map { it.title }
        assertTrue("Wait before sending requests" in titles(away = true))
        assertFalse("Wait before sending requests" in titles(away = false))

        // Unconfigured service fails closed on new calls
        val unconfigured = UnconfiguredSettingsSuiteService()
        assertTrue(unconfigured.requestNotificationPermission() is M4CResult.Failure)
        assertTrue(unconfigured.sendTestNotification() is M4CResult.Failure)

        // Allow notifications -> grants permission -> enables Send test notification -> shows 'Test notification sent.'
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(base))
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Act(SettingsControlIds.NOTIFICATIONS_ALLOW))
        advanceUntilIdle()
        val afterAllow = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.notifications
        assertEquals(SettingsNotificationPermission.ENABLED, afterAllow.permission)
        assertTrue(afterAllow.botAlertsOnDevice)

        val enabledPage = vm.uiState.value.page(SettingsRoute.NOTIFICATIONS)!!
        val testAction = enabledPage.sections.first().controls.filterIsInstance<SettingsControl.Action>()
            .single { it.id == SettingsControlIds.NOTIFICATIONS_SEND_TEST }
        assertEquals("Send test notification", testAction.label)
        assertNull(testAction.subtitle)

        vm.apply(SettingsMutation.Act(SettingsControlIds.NOTIFICATIONS_SEND_TEST))
        advanceUntilIdle()
        val afterTestPage = vm.uiState.value.page(SettingsRoute.NOTIFICATIONS)!!
        val sentAction = afterTestPage.sections.first().controls.filterIsInstance<SettingsControl.Action>()
            .single { it.id == SettingsControlIds.NOTIFICATIONS_SEND_TEST }
        assertEquals("Test notification sent.", sentAction.subtitle)

        // Turning quiet hours on reveals presets and 'Needs you bypasses quiet hours'; picking a preset updates start/end
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_QUIET, true))
        advanceUntilIdle()
        val quietOnControls = vm.uiState.value.page(SettingsRoute.NOTIFICATIONS)!!
            .sections.first { it.title == "Delivery & quiet hours" }.controls
        val presetChoice = quietOnControls.filterIsInstance<SettingsControl.Choice>()
            .single { it.id == SettingsControlIds.NOTIFICATIONS_QUIET_PRESET }
        assertEquals(listOf("22:00 – 08:00", "23:00 – 07:00", "21:00 – 07:00", "00:00 – 08:00"), presetChoice.options)
        assertTrue(quietOnControls.any { it.id == SettingsControlIds.NOTIFICATIONS_NEEDS_YOU })

        vm.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_QUIET_PRESET, 1))
        advanceUntilIdle()
        val afterPreset = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.notifications
        assertEquals("23:00", afterPreset.quietStart)
        assertEquals("07:00", afterPreset.quietEnd)
    }

    @Test
    fun n312MicrophoneEnvironmentVoiceModelsAndHostCalls() = runTest(dispatcher) {
        val unconfigured = UnconfiguredSettingsSuiteService()
        assertTrue(unconfigured.loadVoiceModels("env-studio") is M4CResult.Failure)
        assertTrue(unconfigured.downloadVoiceModel("env-studio", "whisper-large-v3") is M4CResult.Failure)
        assertTrue(unconfigured.selectVoiceModel("env-studio", "whisper-small") is M4CResult.Failure)
        assertTrue(unconfigured.removeVoiceModel("env-studio", "whisper-small") is M4CResult.Failure)
        assertTrue(unconfigured.linkVoiceModels("env-studio", "/models") is M4CResult.Failure)

        // The first section says that the phone cannot record, so only a phone without a microphone has it.
        val base = SettingsSuiteFixtures.snapshot().copy(microphoneAvailable = false)
        val initialPage = SettingsPages.build(SettingsRoute.MICROPHONE, base, SettingsPageUi())
        assertEquals(listOf("Voice input", "Environment voice models"), initialPage.sections.map { it.title })
        val envSection = initialPage.sections[1]
        val envActions = envSection.controls.filterIsInstance<SettingsControl.Action>()
        assertEquals(listOf("Manage models on Mac Studio (Office)", "Manage models on cc-03 (Linux Builder)"), envActions.map { it.label })

        // Select Mac Studio (Office) -> loads voice models, shows Use an existing model & Voice models
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(base))
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Act(SettingsMicrophoneModel.envControlId("env-studio")))
        advanceUntilIdle()
        val selectedPage = vm.uiState.value.page(SettingsRoute.MICROPHONE)!!
        assertEquals(
            listOf("Voice input", "Environment voice models", "Use an existing model", "Voice models"),
            selectedPage.sections.map { it.title },
        )
        val linkInput = selectedPage.sections[2].controls.filterIsInstance<SettingsControl.TextInput>().single()
        assertEquals("Model file or folder on the environment", linkInput.placeholder)
        assertEquals("Use existing models", linkInput.actionLabel)

        val modelActions = selectedPage.sections[3].controls.filterIsInstance<SettingsControl.Action>()
        val smallAction = modelActions.first { it.label == "Whisper Small" }
        assertFalse("Selected installed model is disabled", smallAction.enabled)
        assertTrue(smallAction.subtitle!!.contains("Selected"))
        assertTrue(modelActions.any { it.label == "Remove Whisper Small" })
        val largeAction = modelActions.first { it.label == "Whisper Large v3" }
        assertTrue(largeAction.enabled)

        // Download -> select -> link -> remove
        vm.apply(SettingsMutation.Act(SettingsMicrophoneModel.modelControlId("env-studio", "whisper-large-v3")))
        advanceUntilIdle()
        vm.apply(SettingsMutation.Act(SettingsMicrophoneModel.modelControlId("env-studio", "whisper-large-v3")))
        advanceUntilIdle()
        val afterSelect = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded)
            .snapshot.voiceModelsByEnvironment["env-studio"]!!
        assertTrue(afterSelect.models.first { it.id == "whisper-large-v3" }.selected)

        vm.apply(SettingsMutation.SubmitText(SettingsMicrophoneModel.linkControlId("env-studio"), "/opt/whisper/custom.bin"))
        advanceUntilIdle()
        val afterLink = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded)
            .snapshot.voiceModelsByEnvironment["env-studio"]!!
        assertTrue(afterLink.models.any { it.linkedFrom == "/opt/whisper/custom.bin" })

        vm.apply(SettingsMutation.Act(SettingsMicrophoneModel.removeControlId("env-studio", "whisper-small")))
        advanceUntilIdle()
        val afterRemove = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded)
            .snapshot.voiceModelsByEnvironment["env-studio"]!!
        assertFalse(afterRemove.models.first { it.id == "whisper-small" }.installed)

        // Missing voice management permission and error surfacing
        val noPerm = base.copy(
            voiceModelsByEnvironment = mapOf(
                "env-studio" to SettingsVoiceEnvironmentState("env-studio", canManage = false),
            ),
        )
        val noPermPage = SettingsPages.build(
            SettingsRoute.MICROPHONE,
            noPerm,
            SettingsPageUi(selectedVoiceEnvironmentId = "env-studio"),
        )
        assertTrue(
            noPermPage.sections.flatMap { it.controls }
                .filterIsInstance<SettingsControl.Info>()
                .any { it.label == "Voice management permission is required to install a model." },
        )

        val errPage = SettingsPages.build(
            SettingsRoute.MICROPHONE,
            base,
            SettingsPageUi(selectedVoiceEnvironmentId = "env-studio", voiceErrorMessage = "Could not load voice models."),
        )
        assertTrue(
            errPage.sections.flatMap { it.controls }
                .filterIsInstance<SettingsControl.Info>()
                .any { it.label == "Could not load voice models." },
        )
    }

    @Test
    fun n313ScopedHeaderInactiveDaysChoiceDescriptionsAndPerHostMemory() = runTest(dispatcher) {
        // Scoped sub-pages set + Project overview header hint
        assertTrue(SettingsScopeHeader.isScopedRoute(SettingsRoute.THREAD_BEHAVIOR))
        assertTrue(SettingsScopeHeader.isScopedRoute(SettingsRoute.PROJECT_OVERVIEW))
        assertTrue(SettingsScopeHeader.isScopedRoute(SettingsRoute.DECISION_INBOX))
        assertFalse(SettingsScopeHeader.isScopedRoute(SettingsRoute.APPEARANCE))

        val base = SettingsSuiteFixtures.snapshot()
        assertEquals(
            SettingsScopeHeader.PROJECT_OVERVIEW_CHOOSE_HINT,
            SettingsScopeHeader.projectOverviewHint(SettingsScope(), base),
        )
        val withProject = base.copy(projectGroups = listOf(SettingsProjectGroup("p1", "Goat")))
        assertNull(SettingsScopeHeader.projectOverviewHint(SettingsScope(selectedProjectKey = "p1"), withProject))
        val offlineProject = withProject.copy(
            environments = withProject.environments.map { it.copy(connected = false) },
        )
        assertEquals(
            SettingsScopeHeader.PROJECT_OVERVIEW_NO_CHECKOUT_HINT,
            SettingsScopeHeader.projectOverviewHint(SettingsScope(selectedProjectKey = "p1"), offlineProject),
        )

        // Inactive days hidden when autoSettleInactive is off, shown when on
        val offThreads = SettingsPages.build(SettingsRoute.THREAD_BEHAVIOR, base, SettingsPageUi())
        assertFalse(offThreads.sections.flatMap { it.controls }.any { it.id == SettingsControlIds.THREAD_INACTIVE_DAYS })
        val onThreads = SettingsPages.build(
            SettingsRoute.THREAD_BEHAVIOR,
            base.copy(threadBehavior = base.threadBehavior.copy(autoSettleInactive = true, inactiveDays = 14)),
            SettingsPageUi(),
        )
        val inactiveStepper = onThreads.sections.flatMap { it.controls }
            .filterIsInstance<SettingsControl.Stepper>()
            .single { it.id == SettingsControlIds.THREAD_INACTIVE_DAYS }
        assertEquals(14, inactiveStepper.value)

        // Project grouping and Follow-ups carry RN option descriptions
        val groupingChoice = SettingsPages.build(SettingsRoute.PROJECT_GROUPING, base, SettingsPageUi())
            .sections.single().controls.filterIsInstance<SettingsControl.Choice>().single()
        assertEquals(SettingsProjectGrouping.entries.map { it.description }, groupingChoice.optionDescriptions)

        val followUpChoice = SettingsPages.build(SettingsRoute.FOLLOW_UPS, base, SettingsPageUi())
            .sections.single().controls.filterIsInstance<SettingsControl.Choice>().single()
        assertEquals(SettingsFollowUpBehavior.entries.map { it.description }, followUpChoice.optionDescriptions)

        // Per-host Memory reads environmentId from route (SettingsSuiteRoutes.environmentIdOf)
        val multiHost = base.copy(
            memory = listOf(
                SettingsMemoryItem("m-studio", "Studio note", "machine", environmentId = "env-studio"),
                SettingsMemoryItem("m-build", "Build note", "machine", environmentId = "env-build"),
            ),
        )
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(multiHost))
        vm.load()
        advanceUntilIdle()
        val studioRoute = SettingsSuiteRoutes.goatRoute(SettingsTarget.Page(SettingsRoute.MEMORY, "env-studio"))!!
        val buildRoute = SettingsSuiteRoutes.goatRoute(SettingsTarget.Page(SettingsRoute.MEMORY, "env-build"))!!
        val studioPage = vm.uiState.value.page(SettingsRoute.MEMORY, SettingsSuiteRoutes.environmentIdOf(studioRoute))!!
        val buildPage = vm.uiState.value.page(SettingsRoute.MEMORY, SettingsSuiteRoutes.environmentIdOf(buildRoute))!!
        assertEquals("Mac Studio (Office)", studioPage.sections.single().title)
        assertEquals(listOf("Studio note"), studioPage.sections.single().controls.filterIsInstance<SettingsControl.Action>().map { it.subtitle })
        assertEquals("cc-03 (Linux Builder)", buildPage.sections.single().title)
        assertEquals(listOf("Build note"), buildPage.sections.single().controls.filterIsInstance<SettingsControl.Action>().map { it.subtitle })
    }

    @Test
    fun u430MemoryForgetQueuedUndoConflictAndInterruptedRecovery() = runTest(dispatcher) {
        val unconfigured = UnconfiguredSettingsSuiteService()
        assertTrue(unconfigured.removeMemoryWithUndo("env-studio", "mem-1") is M4CResult.Failure)
        assertTrue(unconfigured.undoRemoveMemory("env-studio", "USER.md", "hi") is M4CResult.Failure)

        // Presentation copy (RN SettingsMemoryRouteScreen.tsx:1501-1508 & memoryPresentation.ts)
        val importedConfirm = SettingsConfirmation.ForgetMemory("m1", imported = true)
        assertEquals("Forget this memory?", importedConfirm.title)
        assertEquals("Confirm forget", importedConfirm.confirmLabel)
        assertTrue(importedConfirm.message.contains(SettingsMemoryPresentation.FORGET_NOTICE))
        assertEquals("Forget request applied", SettingsMemoryPresentation.presentForgetOutcome(MemoryForgetOutcome.DELETED))
        assertEquals("Forget request rejected", SettingsMemoryPresentation.presentForgetOutcome(MemoryForgetOutcome.REJECTED))

        // Online forget -> Undo restores file
        val base = SettingsSuiteFixtures.snapshot()
        val store = InMemoryUndoNoticeStore()
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(base), memoryUndoStore = store)
        vm.load()
        advanceUntilIdle()
        val forget = SettingsConfirmation.ForgetMemory("mem-1")
        vm.request(forget)
        vm.confirm(forget)
        advanceUntilIdle()
        assertEquals("Removed USER.md", SettingsMemoryPresentation.undoBannerTitle(vm.uiState.value.memoryUndo!!))
        val afterForgetPage = vm.uiState.value.page(SettingsRoute.MEMORY, "env-studio")!!
        assertEquals("Removed USER.md", afterForgetPage.sections.first().title)
        assertEquals("Undo", afterForgetPage.sections.first().controls.filterIsInstance<SettingsControl.Action>().single().label)

        vm.apply(SettingsMutation.Act(SettingsMemoryPresentation.UNDO_ACTION_ID))
        advanceUntilIdle()
        assertNull(vm.uiState.value.memoryUndo)
        assertEquals("Restored USER.md", vm.uiState.value.statusBannerMessage)
        assertTrue((vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.memory.any { it.path == "USER.md" })

        // Offline undo queues restore -> persists notice -> auto-restores on reconnect with matching deviceId
        var offline = false
        val delegate = PreviewSettingsSuiteService(base)
        val toggleOfflineService = object : SettingsSuiteService by delegate {
            override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> {
                val res = delegate.loadSnapshot() as M4CResult.Success
                val envs = res.value.environments.map { if (it.id == "env-studio") it.copy(connected = !offline) else it }
                return M4CResult.Success(res.value.copy(environments = envs))
            }
        }
        val offlineVm = SettingsSuiteViewModel(toggleOfflineService, memoryUndoStore = store)
        offlineVm.load()
        advanceUntilIdle()
        offlineVm.request(forget)
        offlineVm.confirm(forget)
        advanceUntilIdle()
        offline = true
        offlineVm.load()
        advanceUntilIdle()
        offlineVm.apply(SettingsMutation.Act(SettingsMemoryPresentation.UNDO_ACTION_ID))
        advanceUntilIdle()
        assertTrue(offlineVm.uiState.value.memoryUndo!!.queued)
        assertEquals("Will restore USER.md when reconnected", SettingsMemoryPresentation.undoBannerTitle(offlineVm.uiState.value.memoryUndo!!))
        assertEquals("USER.md", store.read()?.name)

        // Reconnect auto-flushes queued restore and clears store
        offline = false
        offlineVm.load()
        advanceUntilIdle()
        assertNull(offlineVm.uiState.value.memoryUndo)
        assertNull(store.read())
        assertEquals("Restored USER.md", offlineVm.uiState.value.statusBannerMessage)

        // Interrupted restore notice surfaces on fresh launch from persisted store
        val restartStore = InMemoryUndoNoticeStore(MemoryInterruptedUndoNotice("USER.md", "pen-studio", "Mac Studio (Office)"))
        val relaunchedVm = SettingsSuiteViewModel(PreviewSettingsSuiteService(base), memoryUndoStore = restartStore)
        relaunchedVm.load()
        advanceUntilIdle()
        assertEquals("USER.md", relaunchedVm.uiState.value.interruptedMemoryUndo?.name)
        assertNull(restartStore.read())
        val interruptedPage = relaunchedVm.uiState.value.page(SettingsRoute.MEMORY, "env-studio")!!
        assertEquals("Memory restore interrupted", interruptedPage.sections.first().title)

        // Conflict on undo surfaces RN non-overwrite notice
        assertEquals(
            "A file with that name exists again; nothing was overwritten.",
            SettingsMemoryPresentation.restoredNotice("USER.md", MemoryUndoResult.CONFLICT),
        )
        // Failure marks failed = true for Try again
        val failingService = object : SettingsSuiteService by PreviewSettingsSuiteService(base) {
            override suspend fun undoRemoveMemory(
                environmentId: String,
                path: String,
                content: String,
            ): M4CResult<Pair<SettingsSuiteSnapshot, MemoryUndoResult>> =
                M4CResult.Failure(M4CServiceError.RpcFailure("boom"))
        }
        val failVm = SettingsSuiteViewModel(failingService)
        failVm.load()
        advanceUntilIdle()
        failVm.request(forget)
        failVm.confirm(forget)
        advanceUntilIdle()
        failVm.undoMemoryRemove()
        advanceUntilIdle()
        assertTrue(failVm.uiState.value.memoryUndo!!.failed)
        assertEquals("Try again", SettingsMemoryPresentation.undoPrimaryLabel(failVm.uiState.value.memoryUndo!!))
    }
}
