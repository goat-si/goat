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
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.scheduledtasks.DEFAULT_SCHEDULE_DRAFT
import si.goat.mobile.features.settings.machines.EnvironmentCapabilities
import si.goat.mobile.features.settings.machines.EnvironmentDetailSummary
import si.goat.mobile.features.settings.machines.EnvironmentProviderAdvisory
import si.goat.mobile.features.settings.machines.EnvironmentProviderInfo
import si.goat.mobile.features.settings.machines.EnvironmentProviderUpdateState
import si.goat.mobile.features.settings.machines.MobileHubDisabledReason
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.scheduledtasks.ScheduleMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskContextFields
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskControlIds
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskModelSelection
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRecord
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRoutes
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRuntimeMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskThreadMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskWorkspace
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskWorkspaceStrategy
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.machines.SettingsEnvironmentDetailViewModel
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskEditorViewModel
import si.goat.mobile.features.settings.SettingsSuiteRoutes
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settings.machines.WORKTREE_CLEANUP_OFF
import si.goat.mobile.features.settings.scheduledtasks.WebhookFilterDraft
import si.goat.mobile.features.settings.scheduledtasks.WebhookFilterOp
import si.goat.mobile.features.settings.scheduledtasks.WebhookFilterValue
import si.goat.mobile.features.settings.scheduledtasks.WebhookSignatureConfig
import si.goat.mobile.features.settings.machines.canUpdateEnvironmentProvider
import si.goat.mobile.features.settings.scheduledtasks.createScheduledTaskDraft
import si.goat.mobile.features.settings.scheduledtasks.editScheduledTaskDraft
import si.goat.mobile.features.settings.machines.evaluateMobileHubCandidate
import si.goat.mobile.features.settings.scheduledtasks.hasScheduledTaskDraftChanges
import si.goat.mobile.features.settings.machines.hubConfirmDialogCopy
import si.goat.mobile.features.settings.machines.hubDisabledReasonCopy
import si.goat.mobile.features.settings.machines.isSleepProneMachine
import si.goat.mobile.features.settings.scheduledtasks.offersImportantUpdates
import si.goat.mobile.features.settings.machines.parseWorktreeCleanupNumber
import si.goat.mobile.features.settings.registerSettingsSuite
import si.goat.mobile.features.settings.scheduledtasks.repeatLabel
import si.goat.mobile.features.settings.scheduledtasks.scheduleDraftForTask
import si.goat.mobile.features.settings.scheduledtasks.scheduleFromDraft
import si.goat.mobile.features.settings.scheduledtasks.scheduledTaskContextFields
import si.goat.mobile.features.settings.machines.sessionPermissionsUnavailableMessage
import si.goat.mobile.features.settings.machines.supportsEnvironmentUpdate
import si.goat.mobile.features.settings.target
import si.goat.mobile.features.settings.scheduledtasks.validateScheduledTaskSave
import si.goat.mobile.features.settings.scheduledtasks.withProject
import si.goat.mobile.features.settings.scheduledtasks.withThreadMode
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/**
 * Wave 12F follow-up worker w6: SettingsEnvironmentDetail and SettingsScheduledTask* routes
 * (parity report P3-C, backing N3-14 and U4-16).
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F2RoutesTest {
    private val dispatcher = StandardTestDispatcher()

    @Before fun setUp() { Dispatchers.setMain(dispatcher) }

    @After fun tearDown() { Dispatchers.resetMain() }

    @Test
    fun registersEnvironmentDetailTypedRoute() {
        val registry = GoatDestinationRegistry().apply {
            registerSettingsSuite(PreviewGoatCoreClient())
        }
        assertTrue(registry.isRegistered(GoatRouteName.SettingsEnvironmentDetail))
        assertTrue(registry.canDraw(GoatRoute.SettingsEnvironmentDetail("env-studio")))
    }

    @Test
    fun hubCandidateEvaluationMatchesRnPolicyAndCopy() {
        val studio = EnvironmentDetailSummary(
            environmentId = "env-studio",
            label = "Mac Studio (Office)",
            connected = true,
            enabled = true,
            machineKind = "desktop",
            outdated = false,
        )
        val macbook = EnvironmentDetailSummary(
            environmentId = "env-air",
            label = "MacBook Air",
            connected = true,
            enabled = true,
            machineKind = "laptop",
            outdated = false,
        )
        val disabledBox = studio.copy(environmentId = "env-off", label = "cc-03 (Linux Builder)", enabled = false)
        val outdatedBox = studio.copy(environmentId = "env-old", label = "Old Box", outdated = true)
        val offlineBox = studio.copy(environmentId = "env-down", label = "Down Box", connected = false)

        val currentEval = evaluateMobileHubCandidate(studio, studio)
        assertTrue(currentEval.isCurrentHub)
        assertFalse(currentEval.canSetAsHub)
        assertEquals(MobileHubDisabledReason.ALREADY_HUB, currentEval.disabledReason)

        val laptopEval = evaluateMobileHubCandidate(macbook, studio)
        assertFalse(laptopEval.isCurrentHub)
        assertTrue(laptopEval.canSetAsHub)
        assertTrue(laptopEval.sleepProne)
        assertTrue(isSleepProneMachine("MacBook Air", null))
        assertFalse(isSleepProneMachine("Mac Studio (Office)", "desktop"))

        val confirmOnline = hubConfirmDialogCopy(macbook.label, studio.label, laptopEval)
        assertEquals("Set MacBook Air as main computer?", confirmOnline.title)
        assertTrue(confirmOnline.message.contains("Change your main computer from Mac Studio (Office) to MacBook Air?"))
        assertTrue(confirmOnline.message.contains("Laptops sleep when closed."))

        val offlineHubEval = evaluateMobileHubCandidate(macbook, studio.copy(connected = false))
        assertTrue(offlineHubEval.currentHubOffline)
        val confirmOffline = hubConfirmDialogCopy(macbook.label, studio.label, offlineHubEval)
        assertTrue(confirmOffline.message.contains("Mac Studio (Office) is currently offline. Make MacBook Air your main computer?"))

        assertEquals("Enable this machine before setting it as main computer.", hubDisabledReasonCopy(evaluateMobileHubCandidate(disabledBox, studio).disabledReason!!))
        assertEquals("Update GOAT on this machine before setting it as main computer.", hubDisabledReasonCopy(evaluateMobileHubCandidate(outdatedBox, studio).disabledReason!!))
        assertEquals("Connect this machine before setting it as main computer.", hubDisabledReasonCopy(evaluateMobileHubCandidate(offlineBox, studio).disabledReason!!))
        assertEquals(
            "This environment did not accept your session. Reconnect to try again.",
            sessionPermissionsUnavailableMessage(connected = true, failed = false, rejected = true),
        )
    }

    @Test
    fun worktreeCleanupNumberValidationAndTurnOffMatchRn() {
        assertEquals(null, parseWorktreeCleanupNumber("", 1000).getOrThrow())
        assertEquals(null, parseWorktreeCleanupNumber("   ", 1000).getOrThrow())
        assertEquals(10, parseWorktreeCleanupNumber("10", 1000).getOrThrow())
        assertTrue(parseWorktreeCleanupNumber("0", 1000).isFailure)
        assertTrue(parseWorktreeCleanupNumber("1001", 1000).isFailure)
        assertTrue(parseWorktreeCleanupNumber("3.5", 1000).isFailure)
        assertTrue(parseWorktreeCleanupNumber("abc", 1000).isFailure)

        assertNull(WORKTREE_CLEANUP_OFF.worktreeKeepRecent)
        assertNull(WORKTREE_CLEANUP_OFF.worktreeAfterDays)
        assertEquals(false, WORKTREE_CLEANUP_OFF.worktreeOnArchive)
    }

    @Test
    fun hostUpdateAndProviderMaintenanceRulesMatchRn() {
        assertTrue(supportsEnvironmentUpdate(EnvironmentCapabilities(serverSelfUpdate = "binary")))
        assertFalse(supportsEnvironmentUpdate(EnvironmentCapabilities(serverSelfUpdate = "desktop-managed", desktopAppUpdate = false)))
        assertTrue(supportsEnvironmentUpdate(EnvironmentCapabilities(serverSelfUpdate = "desktop-managed", desktopAppUpdate = true)))
        assertFalse(supportsEnvironmentUpdate(EnvironmentCapabilities(serverSelfUpdate = null)))

        val updatable = EnvironmentProviderInfo(
            instanceId = "codex",
            driver = "codex",
            displayName = "Codex",
            enabled = true,
            installed = true,
            version = "1.0.0",
            status = "ready",
            versionAdvisory = EnvironmentProviderAdvisory(status = "behind_latest", latestVersion = "1.1.0", canUpdate = true),
        )
        assertTrue(canUpdateEnvironmentProvider(updatable))
        assertFalse(canUpdateEnvironmentProvider(updatable.copy(installed = false)))
        assertFalse(canUpdateEnvironmentProvider(updatable.copy(updateState = EnvironmentProviderUpdateState(status = "running"))))
        assertFalse(canUpdateEnvironmentProvider(updatable.copy(compatibilityLatestStatus = "broken")))
    }

    @Test
    fun environmentDetailViewModelLoadsPromotesHubUpdatesCleanupChecksHostAndRefreshesProviders() = runTest(dispatcher) {
        val service = PreviewSettingsSuiteService()
        val missingVm = SettingsEnvironmentDetailViewModel("env-missing", service)
        missingVm.load()
        advanceUntilIdle()
        assertEquals("Environment", missingVm.uiState.value.title)
        assertTrue(missingVm.uiState.value.isMissing)

        val studioVm = SettingsEnvironmentDetailViewModel("env-studio", service)
        studioVm.load()
        advanceUntilIdle()
        assertEquals("Mac Studio (Office)", studioVm.uiState.value.title)
        assertTrue(studioVm.uiState.value.hubCandidate!!.isCurrentHub)
        assertNotNull("Preview is marked seen on load", studioVm.uiState.value.detail?.worktreePreview?.seenAt)
        studioVm.confirmWorktreeCleanupNow()
        advanceUntilIdle()
        assertNull(studioVm.uiState.value.detail?.worktreePreview)

        val codex = studioVm.uiState.value.detail!!.providers.first { it.instanceId == "codex" }
        assertTrue(canUpdateEnvironmentProvider(codex))
        studioVm.updateProvider(codex)
        advanceUntilIdle()
        assertEquals("1.3.0", studioVm.uiState.value.detail!!.providers.first { it.instanceId == "codex" }.version)

        val buildVm = SettingsEnvironmentDetailViewModel("env-build", service)
        buildVm.load()
        advanceUntilIdle()
        assertEquals("cc-03 (Linux Builder)", buildVm.uiState.value.title)
        assertFalse(buildVm.uiState.value.hubCandidate!!.isCurrentHub)
        assertTrue(buildVm.uiState.value.hubCandidate!!.canSetAsHub)

        buildVm.requestSetAsHub()
        assertEquals("Set cc-03 (Linux Builder) as main computer?", buildVm.uiState.value.pendingHubConfirm?.title)
        buildVm.confirmSetAsHub()
        advanceUntilIdle()
        assertTrue(buildVm.uiState.value.hubCandidate!!.isCurrentHub)
        assertEquals("cc-03 (Linux Builder) is now your main computer.", buildVm.uiState.value.notice)

        buildVm.updateWorktreeKeepRecent("12")
        advanceUntilIdle()
        assertEquals(12, buildVm.uiState.value.detail?.worktreeCleanup?.worktreeKeepRecent)
        buildVm.turnOffWorktreeCleanup()
        advanceUntilIdle()
        assertNull(buildVm.uiState.value.detail?.worktreeCleanup?.worktreeKeepRecent)
        assertEquals(false, buildVm.uiState.value.detail?.worktreeCleanup?.worktreeOnArchive)

        buildVm.checkForUpdates()
        advanceUntilIdle()
        val available = buildVm.uiState.value.checkedRelease?.targetVersion
        assertEquals("2.0.1", available)
        buildVm.requestServerUpdate()
        assertEquals("Update cc-03 (Linux Builder)?", buildVm.uiState.value.pendingServerUpdateConfirm?.title)
        buildVm.confirmServerUpdate()
        advanceUntilIdle()
        assertEquals("Updated to 2.0.1.", buildVm.uiState.value.notice)
        assertEquals("2.0.1", buildVm.uiState.value.detail?.serverVersion)

        buildVm.refreshProviders()
        advanceUntilIdle()
        assertEquals("Provider status refreshed.", buildVm.uiState.value.notice)
    }

    @Test
    fun unconfiguredServiceFailsAsNotAttachedForEnvironmentDetailCalls() = runTest(dispatcher) {
        val service = UnconfiguredSettingsSuiteService()
        assertTrue((service.loadEnvironmentDetail("env-studio") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.setEnvironmentAsHub("env-build") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.reconnectEnvironment("env-studio") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.setEnvironmentEnabled("env-studio", false) as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.removeEnvironment("env-studio") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.updateWorktreeCleanup("env-studio", WORKTREE_CLEANUP_OFF) as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.respondWorktreeCleanupPreview("env-studio", "p1", "seen") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.checkEnvironmentUpdate("env-studio") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.updateEnvironmentServer("env-studio", "2.0.1") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.refreshEnvironmentProviders("env-studio") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.updateEnvironmentProvider("env-studio", "codex", "codex") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.loadScheduledTaskEditorData() as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.loadScheduledTaskBranches("env-studio", "proj-goat", "") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.runScheduledTaskNow("env-studio", "t1") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.deleteScheduledTask("env-studio", "t1") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((service.rotateScheduledTaskWebhookToken("env-studio", "t1") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
    }

    @Test
    fun registersScheduledTaskNewRouteAndHelper() {
        val registry = GoatDestinationRegistry().apply {
            registerSettingsSuite(PreviewGoatCoreClient())
        }
        assertTrue(registry.isRegistered(GoatRouteName.SettingsScheduledTaskNew))
        assertTrue(registry.canDraw(checkNotNull(ScheduledTaskRoutes.newTaskRoute())))
        assertEquals(
            SettingsTarget.ScheduledTaskNew,
            SettingsActionEffect.External(ScheduledTaskControlIds.NEW_TASK).target(),
        )
    }

    @Test
    fun scheduleDraftForTaskOpensLegacySubMinuteIntervalAtWritableMinimum() {
        val draft = scheduleDraftForTask(ScheduledTaskSchedule.Interval(everyMs = 30_000L))
        assertEquals(ScheduleMode.INTERVAL, draft.mode)
        assertEquals("1", draft.intervalMinutes)
        assertEquals(ScheduledTaskSchedule.Interval(everyMs = 60_000L), scheduleFromDraft(draft))
    }

    @Test
    fun scheduleFromDraftValidatesFixedTimeAndWeekdays() {
        assertNull(scheduleFromDraft(DEFAULT_SCHEDULE_DRAFT.copy(weekdays = emptyList())))
        assertNull(scheduleFromDraft(DEFAULT_SCHEDULE_DRAFT.copy(timeOfDay = "24:00")))
        assertNull(scheduleFromDraft(DEFAULT_SCHEDULE_DRAFT.copy(timeOfDay = "09:60")))
        assertNull(scheduleFromDraft(DEFAULT_SCHEDULE_DRAFT.copy(timeOfDay = "bad")))
        assertEquals(
            ScheduledTaskSchedule.FixedTime(timeOfDay = "09:00", weekdays = listOf(1, 2, 3, 4, 5)),
            scheduleFromDraft(DEFAULT_SCHEDULE_DRAFT),
        )
        assertEquals(
            ScheduledTaskSchedule.FixedTime(timeOfDay = "9:05", weekdays = null),
            scheduleFromDraft(DEFAULT_SCHEDULE_DRAFT.copy(timeOfDay = "9:05", weekdays = listOf(0, 1, 2, 3, 4, 5, 6))),
        )
        assertEquals("Every day", repeatLabel(listOf(0, 1, 2, 3, 4, 5, 6)))
        assertEquals("Weekdays", repeatLabel(listOf(1, 2, 3, 4, 5)))
        assertEquals("Mon, Wed", repeatLabel(listOf(3, 1)))
        assertEquals("Choose days", repeatLabel(emptyList()))
    }

    @Test
    fun scheduleFromDraftValidatesIntervalMinutes() {
        val valid = listOf(
            "1.5" to 90_000L,
            "2,5" to 150_000L,
            " 2,5 " to 150_000L,
            (60_001.0 / 60_000.0).toString() to 60_001L,
        )
        valid.forEach { (input, expectedMs) ->
            assertEquals(
                "expected $input -> $expectedMs",
                ScheduledTaskSchedule.Interval(everyMs = expectedMs),
                scheduleFromDraft(DEFAULT_SCHEDULE_DRAFT.copy(mode = ScheduleMode.INTERVAL, intervalMinutes = input)),
            )
        }
        listOf("0,5", "2,5,0", "Infinity", "150119987580", "").forEach { bad ->
            assertNull(
                "expected invalid interval $bad",
                scheduleFromDraft(DEFAULT_SCHEDULE_DRAFT.copy(mode = ScheduleMode.INTERVAL, intervalMinutes = bad)),
            )
        }
    }

    @Test
    fun scheduleFromDraftValidatesWebhookDedupeSignatureAndFilters() {
        val signature = WebhookSignatureConfig(header = "x-hub-signature-256", encoding = "hex", prefix = "sha256=")
        val filters = listOf(
            WebhookFilterValue.Text("headers.x-github-event", WebhookFilterOp.EQUALS, "pull_request"),
            WebhookFilterValue.InList("body.label.name", listOf("needs review", "agent:fix")),
        )
        val initial = scheduleDraftForTask(
            ScheduledTaskSchedule.Webhook(
                signature = signature,
                maxDeliveryAgeMinutes = 60,
                replayKey = "{{headers.delivery-id}}",
                coalesceKey = "{{body.id}}",
                coalesceWindowSeconds = 3600,
                filters = filters,
            ),
        )
        val untouched = scheduleFromDraft(initial) as ScheduledTaskSchedule.Webhook
        assertEquals(signature, untouched.signature)
        assertEquals(60, untouched.maxDeliveryAgeMinutes)
        assertEquals("{{headers.delivery-id}}", untouched.replayKey)
        assertEquals("{{body.id}}", untouched.coalesceKey)
        assertEquals(3600, untouched.coalesceWindowSeconds)
        assertNull("Untouched filters are omitted so server keeps stored ones", untouched.filters)

        val clearedFilters = scheduleFromDraft(initial.copy(filters = emptyList())) as ScheduledTaskSchedule.Webhook
        assertEquals(emptyList<WebhookFilterValue>(), clearedFilters.filters)

        assertNull(scheduleFromDraft(initial.copy(filters = listOf(WebhookFilterDraft("f1", "", WebhookFilterOp.EXISTS, "")))))
        assertNull(scheduleFromDraft(initial.copy(replayKey = "literal")))
        assertNull(scheduleFromDraft(initial.copy(coalesceKey = "{{body.bad")))
        listOf("9", "3601", "1.5", "abc").forEach { badWindow ->
            assertNull(scheduleFromDraft(initial.copy(coalesceWindowSeconds = badWindow)))
        }
        listOf("0", "1441", "1.5", "abc").forEach { badAge ->
            assertNull(scheduleFromDraft(initial.copy(maxDeliveryAgeMinutes = badAge)))
        }
    }

    @Test
    fun draftChangesContextFieldsAndThreadModeResetMatchRn() {
        val initial = createScheduledTaskDraft("proj-1", ScheduledTaskModelSelection("codex", "gpt-5"))
        assertFalse(hasScheduledTaskDraftChanges(initial, initial))
        assertTrue(hasScheduledTaskDraftChanges(initial, initial.copy(notificationPolicy = "failed_runs_only")))

        val routineTask = ScheduledTaskRecord(
            id = "goat-bot-check-in:bot",
            environmentId = "env-studio",
            title = "Check in",
            prompt = "Look over my GOAT Bot tasks.",
            enabled = true,
            schedule = ScheduledTaskSchedule.Interval(everyMs = 3_600_000L),
            projectId = "removed-project",
            threadId = "bound",
            threadMode = ScheduledTaskThreadMode.CONTINUE,
            workspaceStrategy = ScheduledTaskWorkspaceStrategy.ExistingWorktree("/checkouts/bot"),
            modelSelection = ScheduledTaskModelSelection("replay", "write-approval"),
            runtimeMode = ScheduledTaskRuntimeMode.APPROVAL_REQUIRED,
            notificationPolicy = "important_updates",
            goatBotRoutine = true,
        )
        val routineDraft = editScheduledTaskDraft(routineTask).copy(projectId = null, modelSelection = null, checkoutPath = "")
        val routineCtx = scheduledTaskContextFields(routineDraft, emptyList())
        assertTrue(routineCtx is ScheduledTaskContextFields.Fields)
        assertEquals("removed-project", (routineCtx as ScheduledTaskContextFields.Fields).projectId)

        val ordinaryTask = routineTask.copy(goatBotRoutine = false)
        val ordinaryDraft = editScheduledTaskDraft(ordinaryTask)
        assertEquals(ScheduledTaskContextFields.ProjectUnavailable, scheduledTaskContextFields(ordinaryDraft, listOf("proj-1")))
        assertEquals(ScheduledTaskContextFields.Incomplete, scheduledTaskContextFields(ordinaryDraft.copy(projectId = null), listOf("proj-1")))
        assertEquals(
            ScheduledTaskContextFields.Incomplete,
            scheduledTaskContextFields(ordinaryDraft.copy(projectId = "proj-1", checkoutPath = " "), listOf("proj-1")),
        )

        assertTrue(offersImportantUpdates(ordinaryDraft))
        val unbound = withThreadMode(ordinaryDraft, ScheduledTaskThreadMode.NEW_THREAD)
        assertEquals("all_runs", unbound.notificationPolicy)
        assertTrue(unbound.notificationPolicyReset)
        assertFalse(offersImportantUpdates(unbound))

        val moved = withProject(ordinaryDraft.copy(workspace = ScheduledTaskWorkspace.WORKTREE, baseRef = "release"), "proj-1")
        assertEquals("proj-1", moved.projectId)
        assertEquals("", moved.baseRef)
        assertEquals("all_runs", moved.notificationPolicy)
        assertTrue(moved.notificationPolicyReset)

        val validationError = validateScheduledTaskSave(
            createScheduledTaskDraft("proj-1", null).copy(title = "", prompt = ""),
            listOf("proj-1"),
            "main",
        )
        assertEquals("Incomplete task", validationError?.title)
    }

    @Test
    fun scheduledTaskNewCreatesTaskThroughEditorViewModel() = runTest(dispatcher) {
        val service = PreviewSettingsSuiteService()
        val vm = SettingsScheduledTaskEditorViewModel(service)
        vm.openNew()
        advanceUntilIdle()
        assertNotNull(vm.uiState.value.draft)
        vm.updateDraft { it.copy(title = "Nightly check", prompt = "Check build health") }
        vm.save()
        advanceUntilIdle()
        assertEquals(1, vm.uiState.value.saveCompletions)
        val catalog = (service.loadScheduledTaskEditorData() as M4CResult.Success).value
        assertTrue(catalog.tasks.any { it.title == "Nightly check" })
    }

    @Test
    fun registersScheduledTaskEditRouteAndSupportsRunNowRotateAndDelete() = runTest(dispatcher) {
        val registry = GoatDestinationRegistry().apply {
            registerSettingsSuite(PreviewGoatCoreClient())
        }
        assertTrue(registry.isRegistered(GoatRouteName.SettingsScheduledTaskEdit))
        val editRoute = checkNotNull(ScheduledTaskRoutes.editTaskRoute("task-daily-checks", "env-studio"))
        assertTrue(registry.canDraw(editRoute))
        assertEquals("task-daily-checks", ScheduledTaskRoutes.taskIdOf(editRoute))
        assertEquals("env-studio", SettingsSuiteRoutes.environmentIdOf(editRoute))
        assertEquals(
            SettingsTarget.ScheduledTaskEdit("task-daily-checks"),
            SettingsActionEffect.External(ScheduledTaskControlIds.editTaskKey("task-daily-checks")).target(),
        )

        // URL token rotation remains a v1 operation. GOAT 2 rotates the signing secret instead.
        val fixture = si.goat.mobile.preview.SettingsSuiteFixtures.snapshot()
        val service = PreviewSettingsSuiteService(fixture.copy(environments = fixture.environments.map {
            it.copy(kind = si.goat.mobile.features.settings.SettingsEnvironmentKind.V1)
        }))
        val vm = SettingsScheduledTaskEditorViewModel(service)
        vm.openEdit("missing-task-id")
        advanceUntilIdle()
        assertTrue(vm.uiState.value.taskMissing)

        vm.openEdit("task-daily-checks", "env-studio")
        advanceUntilIdle()
        assertFalse(vm.uiState.value.taskMissing)
        assertEquals("Daily repository check", vm.uiState.value.draft?.title)

        vm.runNow()
        advanceUntilIdle()
        assertEquals("Started Daily repository check.", vm.uiState.value.statusNotice)

        vm.requestDelete()
        assertEquals("Delete task?", vm.uiState.value.pendingDeleteTitle)
        vm.confirmDelete()
        advanceUntilIdle()
        assertEquals(1, vm.uiState.value.deleteCompletions)

        vm.openEdit("task-webhook-triage", "env-studio")
        advanceUntilIdle()
        val oldUrl = vm.uiState.value.draft?.task?.webhookUrl
        vm.requestRotateWebhook()
        assertTrue(vm.uiState.value.pendingRotateConfirm)
        vm.confirmRotateWebhook()
        advanceUntilIdle()
        assertNotNull(vm.uiState.value.draft?.task?.webhookUrl)
        assertFalse(oldUrl == vm.uiState.value.draft?.task?.webhookUrl)
    }

    @Test
    fun registersScheduledTaskBranchRouteAndFiltersAndSelectsBranch() = runTest(dispatcher) {
        val registry = GoatDestinationRegistry().apply {
            registerSettingsSuite(PreviewGoatCoreClient())
        }
        assertTrue(registry.isRegistered(GoatRouteName.SettingsScheduledTaskBranch))
        assertTrue(registry.canDraw(checkNotNull(ScheduledTaskRoutes.branchPickerRoute())))

        val vm = SettingsScheduledTaskEditorViewModel(PreviewSettingsSuiteService())
        vm.openNew()
        advanceUntilIdle()
        vm.loadBranches("release")
        advanceUntilIdle()
        assertEquals(listOf("release/2.0"), vm.uiState.value.branches.map { it.name })
        vm.selectBranch("release/2.0")
        vm.setStartFromOrigin(false)
        assertEquals("release/2.0", vm.uiState.value.draft?.baseRef)
        assertEquals(false, vm.uiState.value.draft?.startFromOrigin)
    }

    @Test
    fun registersScheduledTaskModelRouteAndUpdatesModelAndRuntimeMode() = runTest(dispatcher) {
        val registry = GoatDestinationRegistry().apply {
            registerSettingsSuite(PreviewGoatCoreClient())
        }
        assertTrue(registry.isRegistered(GoatRouteName.SettingsScheduledTaskModel))
        assertTrue(registry.canDraw(checkNotNull(ScheduledTaskRoutes.modelPickerRoute())))

        val vm = SettingsScheduledTaskEditorViewModel(PreviewSettingsSuiteService())
        vm.openNew()
        advanceUntilIdle()
        val claude = ScheduledTaskModelSelection("claude", "claude-sonnet-4-5")
        vm.selectModel(claude)
        vm.setRuntimeMode(ScheduledTaskRuntimeMode.APPROVAL_REQUIRED)
        assertEquals(claude, vm.uiState.value.draft?.modelSelection)
        assertTrue(vm.uiState.value.draft?.modelSelectionIsExplicit == true)
        assertEquals(ScheduledTaskRuntimeMode.APPROVAL_REQUIRED, vm.uiState.value.draft?.runtimeMode)
    }
}
