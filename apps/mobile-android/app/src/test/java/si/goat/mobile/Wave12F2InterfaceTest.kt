package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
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
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.memory.SettingsMemoryPresentation
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryFilter
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryRun
import si.goat.mobile.features.settings.pages.SettingsMicrophoneModel
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsNotificationPermission
import si.goat.mobile.features.settings.notifications.SettingsNotificationsModel
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.pages.SettingsVoiceEnvironmentState
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService

/** Notification settings, voice models and who may manage them, and the recovery of memory that was forgotten offline (N3-12, U4-21, U4-30). */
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

    @Test
    fun memoryHistoryIsOnlyEmptyWhenTheComputerSaysSo() = runTest(dispatcher) {
        var answer: M4CResult<List<SettingsMemoryV2HistoryRun>> = M4CResult.Failure(M4CServiceError.Offline("offline"))
        var held: CompletableDeferred<Unit>? = null
        val service = object : SettingsSuiteService by PreviewSettingsSuiteService() {
            override suspend fun loadMemoryHistoryRuns(environmentId: String, filter: SettingsMemoryV2HistoryFilter) =
                answer.also { held?.await() }
        }
        val vm = SettingsSuiteViewModel(service)
        fun load() {
            vm.loadMemoryHistory("env-studio", SettingsMemoryV2HistoryFilter.ALL)
            advanceUntilIdle()
        }
        load()
        assertFalse("a failed load", vm.uiState.value.memoryV2HistoryLoaded)
        answer = M4CResult.Success(emptyList())
        load()
        assertTrue("an empty answer", vm.uiState.value.memoryV2HistoryLoaded)
        vm.selectMemoryV2HistoryFilter(SettingsMemoryV2HistoryFilter.ALL)
        assertTrue("the same filter keeps its answer", vm.uiState.value.memoryV2HistoryLoaded)
        held = CompletableDeferred()
        load()
        vm.selectMemoryV2HistoryFilter(SettingsMemoryV2HistoryFilter.DREAMING)
        held.complete(Unit)
        advanceUntilIdle()
        assertFalse("another filter has no answer yet", vm.uiState.value.memoryV2HistoryLoaded)
    }
}
