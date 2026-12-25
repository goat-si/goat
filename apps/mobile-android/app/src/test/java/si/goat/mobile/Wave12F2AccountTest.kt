package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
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
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.pages.ENVIRONMENT_DETAIL_EXTERNAL_PREFIX
import si.goat.mobile.features.settings.machines.OfflineHubRecovery
import si.goat.mobile.features.settings.machines.OfflineHubRecoveryEvaluator
import si.goat.mobile.features.settings.account.PR_ROUTING_CONTROL_PREFIX
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsAccountBusyAction
import si.goat.mobile.features.settings.SettingsAccountDeletion
import si.goat.mobile.features.settings.account.SettingsAccountFormat
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsChecklist
import si.goat.mobile.features.settings.SettingsChecklistPrefs
import si.goat.mobile.features.settings.SettingsChecklistRecoveryAction
import si.goat.mobile.features.settings.SettingsChecklistStep
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsDeletionForm
import si.goat.mobile.features.settings.SettingsDeletionStep
import si.goat.mobile.features.settings.SettingsHubFailoverState
import si.goat.mobile.features.settings.SettingsMachine
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.SettingsPairedDevice
import si.goat.mobile.features.settings.SettingsPullRequestRouting
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.SettingsWebSession
import si.goat.mobile.features.settings.machines.StandbyHubRecoveryPhase
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settings.account.accountModel
import si.goat.mobile.features.settings.machines.checklistTarget
import si.goat.mobile.features.settings.account.deletionInputsEnabled
import si.goat.mobile.features.settings.account.deletionShowsProgress
import si.goat.mobile.features.settings.pages.resolveExternalTarget
import si.goat.mobile.features.settings.pages.shouldShowEmptyState
import si.goat.mobile.features.settings.pages.visibleControls

/**
 * Wave 12F follow-up worker w1 (Account, Deletion, Machines, Hub devices, Setup checklist):
 * N3-03, N3-06, U4-16, N3-07, N3-14, U4-18, U4-19.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F2AccountTest {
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
    fun n303EmptyStateRendersWheneverSuppliedAndNoDataRowsExist() {
        val base = SettingsSuiteFixtures.snapshot()

        // Machines unpaired: has Pair a machine action (not a data row), still shows empty state.
        val unpaired = base.copy(machines = emptyList(), environments = emptyList())
        val machinesPage = SettingsPages.build(SettingsRoute.PAIRED_HOSTS, unpaired, SettingsPageUi())
        assertEquals("No machine paired", machinesPage.emptyTitle)
        assertEquals(
            "Pair this phone with a computer running GOAT to reach its bots, threads, and approvals here.",
            machinesPage.emptyDetail,
        )
        assertTrue(shouldShowEmptyState(machinesPage))
        val pairAction = machinesPage.sections.flatMap { it.controls }
            .filterIsInstance<SettingsControl.Action>()
            .firstOrNull { it.id == SettingsControlIds.PAIR_MACHINE }
        assertNotNull(pairAction)
        assertEquals("Pair a machine", pairAction?.label)

        // Pair a machine action is gated on SettingsTarget.PairMachine (rule c).
        val closedActions = SettingsActions(canOpen = { false }, open = {}, back = {})
        val openActions = SettingsActions(canOpen = { it is SettingsTarget.PairMachine }, open = {}, back = {})
        assertTrue(visibleControls(machinesPage.sections.first(), closedActions).isEmpty())
        assertEquals(1, visibleControls(machinesPage.sections.first(), openActions).size)

        // Hub devices empty: disconnected vs connected hub detail copy.
        val hubDisconnected = SettingsPages.build(SettingsRoute.HUB_DEVICES, unpaired.copy(hubDevices = emptyList()), SettingsPageUi())
        assertEquals("No devices added yet.", hubDisconnected.emptyTitle)
        assertEquals("Select a connected computer in Settings to see its devices.", hubDisconnected.emptyDetail)
        assertTrue(shouldShowEmptyState(hubDisconnected))

        val hubConnectedEmpty = SettingsPages.build(SettingsRoute.HUB_DEVICES, base.copy(hubDevices = emptyList()), SettingsPageUi())
        assertEquals("No devices added yet.", hubConnectedEmpty.emptyTitle)
        assertEquals("Add devices from the computer's Settings on desktop or web.", hubConnectedEmpty.emptyDetail)
        assertTrue(shouldShowEmptyState(hubConnectedEmpty))

        // Decision inbox empty has a Toggle control but 0 data rows -> still shows empty state.
        val decisionsEmpty = SettingsPages.build(SettingsRoute.DECISION_INBOX, base.copy(decisions = emptyList()), SettingsPageUi())
        assertEquals("No open decisions.", decisionsEmpty.emptyTitle)
        assertTrue(shouldShowEmptyState(decisionsEmpty))

        // Scheduled tasks and Licenses empty sections -> show empty state.
        val scheduledEmpty = SettingsPages.build(SettingsRoute.SCHEDULED_TASKS, base.copy(scheduledTasks = emptyList()), SettingsPageUi())
        assertTrue(shouldShowEmptyState(scheduledEmpty))
        val licensesEmpty = SettingsPages.build(SettingsRoute.OPEN_SOURCE_LICENSES, base.copy(licenses = emptyList()), SettingsPageUi())
        assertTrue(shouldShowEmptyState(licensesEmpty))

        // Non-empty page with data rows -> never shows empty state.
        val pairedMachines = SettingsPages.build(SettingsRoute.PAIRED_HOSTS, base, SettingsPageUi())
        assertFalse(shouldShowEmptyState(pairedMachines))
    }

    @Test
    fun n306AccountStatesLabelsAndDangerZoneGatingMatchRn() {
        val base = SettingsSuiteFixtures.snapshot()

        // 1. Unpaired (no GOAT 2 environment).
        val unpairedPage = SettingsPages.build(SettingsRoute.ACCOUNT, base.copy(environments = emptyList()), SettingsPageUi())
        assertEquals("No paired machine connected", unpairedPage.emptyTitle)
        assertTrue(unpairedPage.emptyDetail.orEmpty().contains("Pair a GOAT 2 computer first"))
        assertTrue(shouldShowEmptyState(unpairedPage))
        val pairBtn = unpairedPage.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Action>().single()
        assertEquals("Pair a machine", pairBtn.label)
        assertEquals(SettingsActionEffect.Navigate(SettingsRoute.PAIRED_HOSTS), pairBtn.effect)

        // 2. Loading & Error states.
        val loadingSnap = base.copy(account = base.account.copy(statusLoading = true, statusLoaded = false, statusError = null))
        val loadingPage = SettingsPages.build(SettingsRoute.ACCOUNT, loadingSnap, SettingsPageUi())
        assertTrue(loadingPage.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Info>().any { it.label == "Checking account status\u2026" })

        val errorSnap = base.copy(account = base.account.copy(statusLoading = false, statusLoaded = false, statusError = "Could not load account status."))
        val errorPage = SettingsPages.build(SettingsRoute.ACCOUNT, errorSnap, SettingsPageUi())
        assertTrue(errorPage.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Info>().any { it.label == "Could not load account status." })
        assertTrue(errorPage.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Action>().any { it.label == "Retry" })

        // 3. Pending deletion recovery card hides Danger zone and opens SettingsAccountDelete.
        val pendingSnap = base.copy(
            account = base.account.copy(
                signedIn = false,
                deletionPending = true,
                pendingDeletionEmail = "avery@example.com",
                pendingDeletionAccountId = "acct_avery_chen_001234",
            ),
        )
        val pendingPage = SettingsPages.build(SettingsRoute.ACCOUNT, pendingSnap, SettingsPageUi())
        val pendingSection = pendingPage.sections.first { it.title == "Account deletion pending" }
        val retryAction = pendingSection.controls.filterIsInstance<SettingsControl.Action>().single()
        assertEquals("Retry completing deletion", retryAction.label)
        assertEquals(SettingsActionEffect.Navigate(SettingsRoute.ACCOUNT_DELETE), retryAction.effect)
        assertFalse(pendingPage.sections.any { it.title == "Danger zone" })

        // 4. Deleted banner with partial warnings + afterDeletionUnbindOnly Danger zone gating.
        val deletedStillBound = base.copy(
            account = base.account.copy(
                signedIn = false,
                deletionPending = false,
                deleted = true,
                meshBound = true,
                deletedMeshStillBound = true,
                partialWarnings = listOf(SettingsDeletionStep("mesh_unbind", "failed", "Host offline")),
            ),
        )
        assertTrue(SettingsAccountFormat.afterDeletionUnbindOnly(deletedStillBound.account))
        val deletedPage = SettingsPages.build(SettingsRoute.ACCOUNT, deletedStillBound, SettingsPageUi())
        val deletedBanner = deletedPage.sections.first { it.title == "Account deleted" }
        assertTrue(deletedBanner.controls.filterIsInstance<SettingsControl.Info>().any { it.label == "Mesh binding: Host offline" })
        val afterDeleteDanger = deletedPage.sections.first { it.title == "Danger zone" }.controls
        assertEquals("Finish unbinding mesh", (afterDeleteDanger.single() as SettingsControl.Action).label)
        assertFalse("Delete account hidden in afterDeletionUnbindOnly", afterDeleteDanger.any { it.id == SettingsControlIds.ACCOUNT_DELETE })

        // 5. Signed-in rows: masked vs revealed Account ID, Provider, Early access & relay, Mesh binding, Paired machine.
        val maskedPage = SettingsPages.build(SettingsRoute.ACCOUNT, base, SettingsPageUi(revealAccountId = false))
        val maskedInfos = maskedPage.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Info>()
        assertEquals("acct_\u2022\u2022\u2022\u20221234", maskedInfos.first { it.label == "Account ID" }.value)
        assertEquals("Google", maskedInfos.first { it.label == "Provider" }.value)
        assertEquals("Pro", maskedInfos.first { it.label == "Early access & relay" }.value)
        assertFalse(maskedInfos.any { it.label == "Plan" })
        assertEquals("Bound to account", maskedInfos.first { it.label == "Mesh binding" }.value)
        assertEquals("Mac Studio (Office)", maskedInfos.first { it.label == "Paired machine" }.value)

        val revealedPage = SettingsPages.build(SettingsRoute.ACCOUNT, base, SettingsPageUi(revealAccountId = true))
        val revealedId = revealedPage.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Info>().first { it.label == "Account ID" }.value
        assertEquals("acct_avery_chen_001234", revealedId)

        // 6. Danger zone hides Unbind mesh when unbound.
        val unboundPage = SettingsPages.build(SettingsRoute.ACCOUNT, base.copy(account = base.account.copy(meshBound = false)), SettingsPageUi())
        val unboundDanger = unboundPage.sections.first { it.title == "Danger zone" }.controls
        assertFalse(unboundDanger.any { it.id == SettingsControlIds.ACCOUNT_UNBIND })
        assertTrue(unboundDanger.any { it.id == SettingsControlIds.ACCOUNT_DELETE })

        // 7. Busy labels for sign out and unbind mesh.
        val signingOut = accountModel(base, SettingsPageUi(), busyAction = SettingsAccountBusyAction.LOGOUT)
        val signOutBtn = signingOut.sections.first { it.title == "Session" }.controls.first { it.id == SettingsControlIds.ACCOUNT_SIGN_OUT } as SettingsControl.Action
        assertEquals("Signing out\u2026", signOutBtn.label)
        assertFalse(signOutBtn.enabled)

        val unbinding = accountModel(base, SettingsPageUi(), busyAction = SettingsAccountBusyAction.UNBIND)
        val unbindBtn = unbinding.sections.first { it.title == "Danger zone" }.controls.first { it.id == SettingsControlIds.ACCOUNT_UNBIND } as SettingsControl.Action
        assertEquals("Unbinding mesh\u2026", unbindBtn.label)
        assertFalse(unbindBtn.enabled)

        // 8. Paired devices exclude current and revoked devices and order mesh computers before phones.
        val withDevices = base.copy(
            devices = listOf(
                SettingsPairedDevice("phone-1", "Pixel 9", "android", isMeshComputer = false, isCurrent = false, connected = true),
                SettingsPairedDevice("cur", "Mac Studio (Office)", "macos", isMeshComputer = true, isCurrent = true),
                SettingsPairedDevice("node-2", "Linux Box", "linux", isMeshComputer = true, isCurrent = false),
                SettingsPairedDevice("revoked-1", "Old Phone", "ios", isMeshComputer = false, isCurrent = false, revoked = true),
            ),
        )
        val devicesSection = SettingsPages.build(SettingsRoute.ACCOUNT, withDevices, SettingsPageUi()).sections.first { it.title == "Paired devices" }
        val deviceIds = devicesSection.controls.map { it.id }
        assertEquals(listOf("account.revoke.node-2", "account.revoke.phone-1"), deviceIds)
    }

    @Test
    fun n306WebSessionsRevokeAndBusyStatesWorkThroughService() = runTest(dispatcher) {
        val unconfigured = UnconfiguredSettingsSuiteService()
        assertTrue((unconfigured.revokeWebSession("web-1") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((unconfigured.revokeAllWebSessions() as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)

        val initial = SettingsSuiteFixtures.snapshot().copy(
            webSessions = listOf(
                SettingsWebSession("w1", "https://app.goat.si", "Chrome", "US", connected = true, remainingLabel = "15m left"),
                SettingsWebSession("w2", "https://beta.goat.si", "Firefox", "KR", connected = false, remainingLabel = "2h left"),
            ),
        )
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(initial))
        vm.load()
        advanceUntilIdle()
        vm.revokeWebSession("w1")
        advanceUntilIdle()
        val afterOne = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.webSessions
        assertEquals(listOf("w2"), afterOne.map { it.sessionId })
        assertEquals("Temporary web session revoked.", vm.uiState.value.webSessionNotice)

        vm.revokeAllWebSessions()
        advanceUntilIdle()
        val afterAll = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.webSessions
        assertTrue(afterAll.isEmpty())
        assertEquals("All temporary web sessions revoked.", vm.uiState.value.webSessionNotice)

        // Busy state while SignOut confirmation is in flight.
        val gate = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
        val delegate = PreviewSettingsSuiteService(initial)
        val slowService = object : SettingsSuiteService by delegate {
            override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> = gate.await()
        }
        val slowVm = SettingsSuiteViewModel(slowService)
        slowVm.load()
        advanceUntilIdle()
        val signOut = SettingsConfirmation.SignOut("Avery Chen", "Mac Studio (Office)")
        slowVm.request(signOut)
        slowVm.confirm(signOut)
        runCurrent()
        assertEquals(SettingsAccountBusyAction.LOGOUT, slowVm.uiState.value.accountBusyAction)
        gate.complete(M4CResult.Success(initial.copy(account = initial.account.copy(signedIn = false))))
        advanceUntilIdle()
        assertNull(slowVm.uiState.value.accountBusyAction)
    }

    @Test
    fun u416MachinesPageShowsHubCardMachineRowsAndGatedActions() {
        val base = SettingsSuiteFixtures.snapshot()
        val page = SettingsPages.build(SettingsRoute.PAIRED_HOSTS, base, SettingsPageUi())
        val allControls = page.sections.flatMap { it.controls }

        // Change machine primary action gated on PairMachine.
        val changeMachine = allControls.filterIsInstance<SettingsControl.Action>().first { it.id == SettingsControlIds.PAIR_MACHINE }
        assertEquals("Change machine", changeMachine.label)
        assertEquals("Mac Studio (Office)", changeMachine.subtitle)
        val noPair = SettingsActions(canOpen = { it !is SettingsTarget.PairMachine }, open = {}, back = {})
        assertTrue(visibleControls(page.sections.first(), noPair).isEmpty())

        // Hub card with Fleet count and body copy.
        val hubSection = page.sections.first { it.title == "Main computer" }
        assertEquals("Always-on primary machine that coordinates your fleet, mobile sync, and bots.", hubSection.footer)
        val hubInfos = hubSection.controls.filterIsInstance<SettingsControl.Info>()
        assertEquals("Mac Studio (Office)", hubInfos.first { it.label == "Main computer" }.value)
        assertEquals("Fleet 2/2 online", hubInfos.first { it.label == "Fleet" }.value)

        // Machine rows resolve to SettingsTarget.EnvironmentDetail(id) and gate on canOpen.
        val studioRow = allControls.filterIsInstance<SettingsControl.Action>().first { it.id == "machines.env.env-studio" }
        val buildRow = allControls.filterIsInstance<SettingsControl.Action>().first { it.id == "machines.env.env-build" }
        assertEquals("Mac Studio (Office)", studioRow.label)
        assertEquals("cc-03 (Linux Builder)", buildRow.label)
        assertEquals(
            SettingsTarget.EnvironmentDetail("env-studio"),
            resolveExternalTarget(studioRow.effect as SettingsActionEffect.External),
        )
        assertEquals(ENVIRONMENT_DETAIL_EXTERNAL_PREFIX + "env-build", (buildRow.effect as SettingsActionEffect.External).key)
        val machineSection = page.sections.first { s -> s.controls.any { it.id == "machines.env.env-studio" } }
        val onlyStudioOpen = SettingsActions(canOpen = { it == SettingsTarget.EnvironmentDetail("env-studio") }, open = {}, back = {})
        assertEquals(listOf("machines.env.env-studio"), visibleControls(machineSection, onlyStudioOpen).map { it.id })

        // No Hub selected fallback when no machine is Hub.
        val noHub = base.copy(
            machines = listOf(
                SettingsMachine("env-studio", "Mac Studio (Office)", isHub = false, online = true),
                SettingsMachine("env-build", "cc-03 (Linux Builder)", isHub = false, online = false),
            ),
        )
        val noHubPage = SettingsPages.build(SettingsRoute.PAIRED_HOSTS, noHub, SettingsPageUi())
        val noHubSection = noHubPage.sections.first { it.title == "Main computer" }
        assertEquals("No main computer selected", noHubSection.controls.filterIsInstance<SettingsControl.Info>().first { it.label == "Main computer" }.value)
        assertEquals("Fleet 1/2 online", noHubSection.controls.filterIsInstance<SettingsControl.Info>().first { it.label == "Fleet" }.value)
        assertEquals("Pair a machine", (noHubPage.sections.first().controls.single() as SettingsControl.Action).label)
    }

    @Test
    fun n307DeleteFormTitleInputLocksDeletionStepsAndProgressState() {
        val base = SettingsSuiteFixtures.snapshot()

        // Title uses model ('Complete account deletion' in retry mode).
        val normalPage = SettingsPages.build(SettingsRoute.ACCOUNT_DELETE, base, SettingsPageUi())
        assertEquals("Delete account", normalPage.title)
        val retrySnap = base.copy(account = base.account.copy(deletionPending = true))
        val retryPage = SettingsPages.build(SettingsRoute.ACCOUNT_DELETE, retrySnap, SettingsPageUi())
        assertEquals("Complete account deletion", retryPage.title)

        // Email & phrase inputs disabled while submitting, mutating, or polling (deletionInFlight).
        val idleForm = SettingsDeletionForm()
        assertTrue(deletionInputsEnabled(base.account, idleForm, isMutating = false))
        assertFalse(deletionInputsEnabled(base.account, idleForm.copy(submitting = true), isMutating = false))
        assertFalse(deletionInputsEnabled(base.account, idleForm, isMutating = true))
        assertFalse(deletionInputsEnabled(base.account.copy(deletionInFlight = true), idleForm, isMutating = false))

        // Progress indicator shown while busy or polling.
        assertFalse(deletionShowsProgress(base.account, idleForm))
        assertTrue(deletionShowsProgress(base.account, idleForm.copy(submitting = true)))
        assertTrue(deletionShowsProgress(base.account.copy(deletionInFlight = true), idleForm))

        // Deletion steps card populates from stepLabel / stepStatus / detail.
        val withSteps = base.copy(
            account = base.account.copy(
                deletionSteps = listOf(
                    SettingsDeletionStep("cloud_account", "ok"),
                    SettingsDeletionStep("mesh_unbind", "failed", "Host unreachable"),
                    SettingsDeletionStep("relay_revoke", "in_progress"),
                ),
            ),
        )
        val stepsPage = SettingsPages.build(SettingsRoute.ACCOUNT_DELETE, withSteps, SettingsPageUi())
        val stepsSection = stepsPage.sections.first { it.title == "Deletion steps" }
        val stepRows = stepsSection.controls.filterIsInstance<SettingsControl.Info>()
        assertEquals(
            listOf(
                "Cloud account" to "Done",
                "Mesh binding" to "Failed \u00b7 Host unreachable",
                "Relay access" to "In progress",
            ),
            stepRows.map { it.label to it.value },
        )
        assertEquals("Done", SettingsAccountDeletion.stepDetailText(SettingsDeletionStep("cloud_account", "ok")))
    }

    @Test
    fun n314SetupChecklistPersistsCollapseStartsExpandedRecoversAndRoutesComputerUse() = runTest(dispatcher) {
        val unconfigured = UnconfiguredSettingsSuiteService()
        assertTrue((unconfigured.setChecklistDismissed(true) as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)
        assertTrue((unconfigured.resetChecklistProgress() as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)

        // Starts expanded while incomplete and undismissed; collapses when dismissed or allDone.
        assertFalse(SettingsChecklist.isCollapsed(dismissed = false, done = 1, total = 3))
        assertTrue(SettingsChecklist.isCollapsed(dismissed = true, done = 1, total = 3))
        assertTrue(SettingsChecklist.isCollapsed(dismissed = false, done = 3, total = 3))
        assertFalse(SettingsChecklist.isCollapsed(dismissed = false, done = 3, total = 3, reviewOpen = true))

        // Recovery copy for RESUME/ADVANCE vs ESCAPE_HATCH vs NONE.
        assertNull(SettingsChecklist.recoveryMessage(SettingsChecklistRecoveryAction.NONE))
        assertTrue(SettingsChecklist.recoveryMessage(SettingsChecklistRecoveryAction.RESUME).orEmpty().contains("interrupted"))
        assertTrue(SettingsChecklist.recoveryMessage(SettingsChecklistRecoveryAction.ESCAPE_HATCH).orEmpty().contains("restarted several times"))

        // Computer Use routes to connected environment detail, falling back to Machines when none connected.
        assertEquals(
            SettingsTarget.EnvironmentDetail("env-studio"),
            checklistTarget(SettingsChecklistStep.COMPUTER_USE, connectedEnvironmentId = "env-studio"),
        )
        assertEquals(
            SettingsTarget.Page(SettingsRoute.PAIRED_HOSTS),
            checklistTarget(SettingsChecklistStep.COMPUTER_USE, connectedEnvironmentId = null),
        )

        // Service persists collapse state and resets recovery progress across reloads.
        val initial = SettingsSuiteFixtures.snapshot().copy(
            checklist = SettingsChecklistPrefs(
                dismissed = false,
                recoveryAction = SettingsChecklistRecoveryAction.RESUME,
                skippedStepIds = setOf("notifications"),
            ),
        )
        val service = PreviewSettingsSuiteService(initial)
        val vm = SettingsSuiteViewModel(service)
        vm.load()
        advanceUntilIdle()
        vm.setChecklistDismissed(true)
        advanceUntilIdle()
        assertTrue((vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.checklist.dismissed)

        val reopened = SettingsSuiteViewModel(service)
        reopened.load()
        advanceUntilIdle()
        assertTrue((reopened.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.checklist.dismissed)

        reopened.resetChecklistProgress()
        advanceUntilIdle()
        val afterReset = (reopened.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.checklist
        assertEquals(SettingsChecklistRecoveryAction.NONE, afterReset.recoveryAction)
        assertTrue(afterReset.skippedStepIds.isEmpty())
    }

    @Test
    fun u418OfflineHubRecoveryStandbyPromotionConfirmAndReconnect() = runTest(dispatcher) {
        val unconfigured = UnconfiguredSettingsSuiteService()
        assertTrue((unconfigured.reconnectMachine("env-studio") as M4CResult.Failure).error is M4CServiceError.CoreBindingNotAttached)

        // Sleep-prone classification matches hubPolicy.ts:40.
        assertTrue(OfflineHubRecoveryEvaluator.isSleepProne("MacBook Air"))
        assertTrue(OfflineHubRecoveryEvaluator.isSleepProne("Office Machine", "laptop"))
        assertFalse(OfflineHubRecoveryEvaluator.isSleepProne("Mac Studio (Office)"))
        assertFalse(OfflineHubRecoveryEvaluator.isSleepProne("lidge-linux"))

        // Offline Hub with desktop + laptop standbys prefers non-sleep-prone desktop standby.
        val offlineHub = SettingsMachine("hub-1", "Mac Studio", isHub = true, online = false)
        val laptop = SettingsMachine("lap-1", "MacBook Pro", isHub = false, online = true)
        val server = SettingsMachine("srv-1", "cc-03 (Linux Builder)", isHub = false, online = true)
        val recovery = OfflineHubRecoveryEvaluator.evaluate(listOf(offlineHub, laptop, server))
        assertTrue(recovery is OfflineHubRecovery.HubOfflineStandbyAvailable)
        val available = recovery as OfflineHubRecovery.HubOfflineStandbyAvailable
        assertEquals("srv-1", available.standby.id)
        assertEquals("Main computer (Mac Studio) is offline", OfflineHubRecoveryEvaluator.title(available))
        assertEquals("Switch to cc-03 (Linux Builder) now or make it your main computer.", OfflineHubRecoveryEvaluator.detail(available))

        // Confirm copy includes laptop sleep warning only when sleep-prone.
        val desktopConfirm = OfflineHubRecoveryEvaluator.promoteConfirmation(available)!!
        assertEquals("Set cc-03 (Linux Builder) as main computer?", desktopConfirm.title)
        assertEquals("Set as main computer", desktopConfirm.confirmLabel)
        assertFalse(desktopConfirm.message.contains("Laptops sleep"))

        val laptopOnly = OfflineHubRecoveryEvaluator.evaluate(listOf(offlineHub, laptop))
        val laptopConfirm = OfflineHubRecoveryEvaluator.promoteConfirmation(laptopOnly)!!
        assertTrue(laptopConfirm.message.contains("Laptops sleep when closed."))

        // Failed over to standby with checking phase.
        val failedOver = OfflineHubRecoveryEvaluator.evaluate(
            listOf(offlineHub, server),
            SettingsHubFailoverState(activeHubId = "srv-1", failedOver = true, failbackProbeId = "hub-1"),
        )
        assertTrue(failedOver is OfflineHubRecovery.FailedOverToStandby)
        assertEquals(StandbyHubRecoveryPhase.CHECKING, (failedOver as OfflineHubRecovery.FailedOverToStandby).recoveryPhase)
        assertEquals("Connected through standby computer cc-03 (Linux Builder)", OfflineHubRecoveryEvaluator.title(failedOver))
        assertEquals("Checking whether Mac Studio is back. This phone moves back to it automatically.", OfflineHubRecoveryEvaluator.detail(failedOver))

        // Confirming PromoteHub updates isHub and clears failover through the service.
        val snap = SettingsSuiteFixtures.snapshot().copy(
            machines = listOf(offlineHub, server),
            hubFailover = SettingsHubFailoverState(activeHubId = "srv-1", failedOver = true),
        )
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(snap))
        vm.load()
        advanceUntilIdle()
        vm.request(desktopConfirm)
        vm.confirm(desktopConfirm)
        advanceUntilIdle()
        val afterPromote = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertTrue(afterPromote.machines.first { it.id == "srv-1" }.isHub)
        assertFalse(afterPromote.machines.first { it.id == "hub-1" }.isHub)
        assertFalse(afterPromote.hubFailover.failedOver)

        // No-standby offline Hub offers reconnect.
        val noStandbySnap = SettingsSuiteFixtures.snapshot().copy(
            machines = listOf(offlineHub, server.copy(online = false)),
        )
        val noStandby = OfflineHubRecoveryEvaluator.evaluate(noStandbySnap.machines)
        assertTrue(noStandby is OfflineHubRecovery.HubOfflineNoStandby)
        val vm2 = SettingsSuiteViewModel(PreviewSettingsSuiteService(noStandbySnap))
        vm2.load()
        advanceUntilIdle()
        vm2.reconnectMachine("hub-1")
        advanceUntilIdle()
        assertTrue((vm2.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.machines.first { it.id == "hub-1" }.online)
    }

    @Test
    fun u419PullRequestRoutingSectionPersistsPermissionPerMachine() = runTest(dispatcher) {
        val base = SettingsSuiteFixtures.snapshot()
        val unpairedPage = SettingsPages.build(SettingsRoute.PAIRED_HOSTS, base.copy(machines = emptyList()), SettingsPageUi())
        assertFalse(unpairedPage.sections.any { it.title == "Pull request routing" })

        val pairedPage = SettingsPages.build(SettingsRoute.PAIRED_HOSTS, base, SettingsPageUi())
        val routingSection = pairedPage.sections.first { it.title == "Pull request routing" }
        assertEquals(
            "Choose environments you trust to share PR data and use each other's source control access. Enable both environments. This applies only to this client.",
            routingSection.footer,
        )
        val studioChoice = routingSection.controls.filterIsInstance<SettingsControl.Choice>().first { it.id == PR_ROUTING_CONTROL_PREFIX + "env-studio" }
        assertEquals(listOf("Off", "Read PRs", "Read and act"), studioChoice.options)
        assertEquals(0, studioChoice.selectedIndex)

        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(base))
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Choose(PR_ROUTING_CONTROL_PREFIX + "env-studio", SettingsPullRequestRouting.READ_WRITE.ordinal))
        advanceUntilIdle()
        val updated = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertEquals(SettingsPullRequestRouting.READ_WRITE, updated.machines.first { it.id == "env-studio" }.pullRequestRouting)
        assertEquals(SettingsPullRequestRouting.OFF, updated.machines.first { it.id == "env-build" }.pullRequestRouting)

        // Unknown machine and out-of-range index fail cleanly.
        val service = PreviewSettingsSuiteService(base)
        assertTrue((service.apply(SettingsMutation.Choose(PR_ROUTING_CONTROL_PREFIX + "missing", 1)) as M4CResult.Failure).error is M4CServiceError.NotFound)
        assertTrue((service.apply(SettingsMutation.Choose(PR_ROUTING_CONTROL_PREFIX + "env-studio", 99)) as M4CResult.Failure).error is M4CServiceError.ValidationFailed)
    }
}
